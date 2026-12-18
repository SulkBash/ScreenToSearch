// Apache-2.0 license
// Adapted from RapidAI / RapidOCR
// https://github.com/RapidAI/RapidOCR/blob/92aec2c1234597fa9c3c270efd2600c83feecd8d/dotnet/RapidOcrOnnxCs/OcrLib/DbNet.cs

using System.Buffers;
using Clipper2Lib;
using Microsoft.ML.OnnxRuntime;
using Microsoft.ML.OnnxRuntime.Tensors;
using SkiaSharp;

namespace RapidOcrNet;

public sealed class TextDetector : IDisposable
{
    // PP-OCRv6 detector normalization.
    private static readonly float[] DefaultMeanValues = [127.5F, 127.5F, 127.5F];
    private static readonly float[] DefaultNormValues = [1.0F / 127.5F, 1.0F / 127.5F, 1.0F / 127.5F];

    // Per-instance normalization LUT, set at InitModel time.
    private float[] _normLut = OcrUtils.BuildNormLut(DefaultMeanValues, DefaultNormValues);

    private InferenceSession _dbNet = null!;
    private string _inputName = "";

    public TextDetector()
    {
    }

    public void InitModel(string path, SessionOptions op)
    {
        if (!File.Exists(path))
        {
            throw new FileNotFoundException($"Detector model file does not exist: '{path}'.");
        }

        _dbNet = new InferenceSession(path, op);
        _inputName = _dbNet.InputMetadata.Keys.First();
    }

    /// <summary>
    /// Initialize the detector with explicit pixel-space normalization. <paramref name="mean"/>
    /// and <paramref name="std"/> are in pixel space (e.g. 0.5 maps to 127.5). The std is
    /// inverted internally so the existing <c>(pixel - mean) * (1/std)</c> normalization math
    /// is preserved. Use this for PP-OCRv6 detectors, which expect mean/std (127.5, 127.5).
    /// </summary>
    public void InitModel(string path, float[] mean, float[] std, SessionOptions op)
    {
        ArgumentNullException.ThrowIfNull(mean);
        ArgumentNullException.ThrowIfNull(std);
        if (mean.Length != 3 || std.Length != 3)
        {
            throw new ArgumentException("Detector mean and std must each have exactly 3 channel values.");
        }

        InitModel(path, op);

        var norm = new float[3];
        for (int c = 0; c < 3; c++)
        {
            if (std[c] == 0F)
            {
                throw new ArgumentException("Detector std values must be non-zero.", nameof(std));
            }

            norm[c] = 1.0F / std[c];
        }

        _normLut = OcrUtils.BuildNormLut(mean, norm);
    }

    public void InitModel(string path, int numThread)
    {
        using var sessionOptions = RapidOcr.GetDefaultSessionOptions(numThread);
        InitModel(path, sessionOptions);
    }

    /// <param name="cancellationToken">
    /// Observed before the run and, through <see cref="RunOptions.Terminate"/>, during it.
    /// Detection is a single inference over the whole page, so without that the stage would only
    /// be interruptible at its edges — which, on a large image, is no interruption at all.
    /// </param>
    /// <exception cref="OperationCanceledException">
    /// <paramref name="cancellationToken"/> was cancelled before or during the inference.
    /// </exception>
    public IReadOnlyList<TextBox>? GetTextBoxes(SKBitmap src, ScaleParam scale, float boxScoreThresh, float boxThresh,
        float unClipRatio, CancellationToken cancellationToken = default)
    {
        int dstW = scale.DstWidth;
        int dstH = scale.DstHeight;
        int totalFloats = 3 * dstH * dstW;
        float[] tensorPool = ArrayPool<float>.Shared.Rent(totalFloats);
        try
        {
            if (src.Width == dstW && src.Height == dstH)
            {
                OcrUtils.FillNormalizedPlanar(src, tensorPool.AsSpan(0, totalFloats), dstW, dstH * dstW, _normLut);
            }
            else
            {
                using var srcResize = src.Resize(new SKSizeI(dstW, dstH), OcrUtils.NetworkSampling);
                OcrUtils.FillNormalizedPlanar(srcResize, tensorPool.AsSpan(0, totalFloats), dstW, dstH * dstW, _normLut);
            }

            var inputTensors = new DenseTensor<float>(tensorPool.AsMemory(0, totalFloats), [1, 3, dstH, dstW]);
            IReadOnlyCollection<NamedOnnxValue> inputs =
            [
                NamedOnnxValue.CreateFromTensor(_inputName, inputTensors)
            ];

            using var results = OrtRun.Run(_dbNet, inputs, cancellationToken);
            return GetTextBoxes(results[0], dstH, dstW, scale, boxScoreThresh, boxThresh, unClipRatio);
        }
        catch (Exception ex) when (ex is not OperationCanceledException)
        {
            System.Diagnostics.Debug.WriteLine(ex.Message + ex.StackTrace);
        }
        finally
        {
            ArrayPool<float>.Shared.Return(tensorPool);
        }

        return null;
    }

    private static SKPoint[][] FindContours(ReadOnlySpan<byte> array, int rows, int cols)
    {
        int[]? vPool = null;
        try
        {
            Span<int> v = array.Length <= 256 ? stackalloc int[array.Length] : vPool = ArrayPool<int>.Shared.Rent(array.Length);

            for (int i = 0; i < array.Length; i++)
            {
                v[i] = array[i];
            }

            var contours = PContour.FindContours(v, cols, rows);

            var result = new List<SKPoint[]>(contours.Count);
            foreach (var c in contours)
            {
                if (!c.isHole)
                {
                    result.Add(PContour.ApproxPolyDP(c.GetSpan(), 1));
                }
            }
            return result.ToArray();
        }
        finally
        {
            if (vPool is not null)
            {
                ArrayPool<int>.Shared.Return(vPool);
            }
        }
    }

    /// <summary>
    /// Exact 3x3 binary box dilation (radius 1) via two separable 1D passes (horizontal OR, then vertical OR).
    /// Replaces allocating two full-frame Skia bitmaps + SKCanvas + SKImageFilter.CreateDilate.
    /// </summary>
    private static void DilateBinary3x3(ReadOnlySpan<byte> src, Span<byte> tmp, Span<byte> dst, int rows, int cols)
    {
        for (int y = 0; y < rows; y++)
        {
            int row = y * cols;
            if (cols == 1)
            {
                tmp[row] = src[row];
                continue;
            }
            tmp[row] = (byte)(src[row] | src[row + 1]);
            for (int x = 1; x < cols - 1; x++)
            {
                tmp[row + x] = (byte)(src[row + x - 1] | src[row + x] | src[row + x + 1]);
            }
            tmp[row + cols - 1] = (byte)(src[row + cols - 2] | src[row + cols - 1]);
        }

        if (rows == 1)
        {
            tmp.Slice(0, cols).CopyTo(dst);
            return;
        }

        for (int x = 0; x < cols; x++)
        {
            dst[x] = (byte)(tmp[x] | tmp[cols + x]);
        }
        for (int y = 1; y < rows - 1; y++)
        {
            int prev = (y - 1) * cols;
            int curr = y * cols;
            int next = (y + 1) * cols;
            for (int x = 0; x < cols; x++)
            {
                dst[curr + x] = (byte)(tmp[prev + x] | tmp[curr + x] | tmp[next + x]);
            }
        }
        int last = (rows - 1) * cols;
        int beforeLast = (rows - 2) * cols;
        for (int x = 0; x < cols; x++)
        {
            dst[last + x] = (byte)(tmp[beforeLast + x] | tmp[last + x]);
        }
    }

    private IReadOnlyList<TextBox> GetTextBoxes(DisposableNamedOnnxValue outputTensor, int rows, int cols,
        ScaleParam s, float boxScoreThresh, float boxThresh, float unClipRatio)
    {
        const float maxSideThresh = 3.0f; // Long Edge Threshold
        var rsBoxes = new List<TextBox>();

        ReadOnlySpan<float> predData;
        if (outputTensor.AsTensor<float>() is DenseTensor<float> dt)
        {
            predData = dt.Buffer.Span;
        }
        else
        {
            predData = outputTensor.AsEnumerable<float>().ToArray();
        }

        int pixelCount = rows * cols;
        byte[] thresholdPool = ArrayPool<byte>.Shared.Rent(pixelCount);
        byte[] tmpPool = ArrayPool<byte>.Shared.Rent(pixelCount);
        byte[] dilatedPool = ArrayPool<byte>.Shared.Rent(pixelCount);
        SKPoint[][] contours;
        try
        {
            Span<byte> thresholdMat = thresholdPool.AsSpan(0, pixelCount);
            for (int i = 0; i < pixelCount; i++)
            {
                thresholdMat[i] = predData[i] > boxThresh ? (byte)1 : (byte)0;
            }

            Span<byte> dilatedMat = dilatedPool.AsSpan(0, pixelCount);
            DilateBinary3x3(thresholdMat, tmpPool.AsSpan(0, pixelCount), dilatedMat, rows, cols);
            contours = FindContours(dilatedMat, rows, cols);
        }
        finally
        {
            ArrayPool<byte>.Shared.Return(thresholdPool);
            ArrayPool<byte>.Shared.Return(tmpPool);
            ArrayPool<byte>.Shared.Return(dilatedPool);
        }

        for (int i = 0; i < contours.Length; i++)
        {
            var contour = contours[i];
            if (contour.Length <= 2)
            {
                continue;
            }

            SKPoint[] minBox = GetMiniBox(contour, out float minSide, out float boxW, out float boxH);
            if (float.IsNaN(minSide) || minSide < maxSideThresh)
            {
                continue;
            }

            // Score the complete contour directly on the float probability map (zero Skia allocations).
            double score = GetScoreFast(contour, predData, cols, rows);
            if (score < boxScoreThresh)
            {
                continue;
            }

            SKPoint[]? clipBox = Unclip(minBox, boxW, boxH, unClipRatio);
            if (clipBox is null)
            {
                continue;
            }

            ReadOnlySpan<SKPoint> clipMinBox = GetMiniBox(clipBox, out minSide, out _, out _);
            if (float.IsNaN(minSide) || minSide < maxSideThresh + 2)
            {
                continue;
            }

            var finalPoints = new SKPointI[clipMinBox.Length];

            for (int j = 0; j < clipMinBox.Length; j++)
            {
                var item = clipMinBox[j];
                int x = (int)(item.X / s.ScaleWidth);
                int ptx = Math.Min(Math.Max(x, 0), s.SrcWidth);

                int y = (int)(item.Y / s.ScaleHeight);
                int pty = Math.Min(Math.Max(y, 0), s.SrcHeight);

                finalPoints[j] = new SKPointI(ptx, pty);
            }

            rsBoxes.Add(new TextBox
            {
                Score = (float)score,
                BoxPoints = finalPoints
            });
        }

        return SortBoxesInReadingOrder(rsBoxes);
    }

    /// <summary>
    /// Stable top-to-bottom, then left-to-right ordering within each line.
    /// Matches PP-OCR <c>TextDetector.sorted_boxes</c>: boxes within 10 pixels of
    /// vertical proximity are considered the same line.
    /// </summary>
    private const int LineSortYThreshold = 10;

    private static List<TextBox> SortBoxesInReadingOrder(List<TextBox> boxes)
    {
        if (boxes.Count < 2)
        {
            return boxes;
        }

        // Stable sort by top-left Y.
        var ySorted = boxes
            .Select((b, i) => (box: b, originalIndex: i))
            .OrderBy(t => t.box.BoxPoints[0].Y)
            .ToList();

        // Assign line IDs based on adjacent Y gaps.
        var lineIds = new int[ySorted.Count];
        for (int i = 1; i < ySorted.Count; i++)
        {
            int dy = ySorted[i].box.BoxPoints[0].Y - ySorted[i - 1].box.BoxPoints[0].Y;
            lineIds[i] = dy >= LineSortYThreshold ? lineIds[i - 1] + 1 : lineIds[i - 1];
        }

        return ySorted
            .Select((t, i) => (t.box, line: lineIds[i]))
            .OrderBy(t => t.line)
            .ThenBy(t => t.box.BoxPoints[0].X)
            .Select(t => t.box)
            .ToList();
    }

    /// <summary>
    /// Gets the mini box.
    /// </summary>
    /// <param name="contours"></param>
    /// <param name="minEdgeSize"><see cref="float.NaN"/> if not valid.</param>
    private static SKPoint[] GetMiniBox(SKPoint[] contours, out float minEdgeSize, out float width, out float height)
    {
        SKPoint[] points = GeometryExtensions.MinimumAreaRectangle(contours);

        if (points.Length < 4)
        {
            minEdgeSize = float.NaN;
            width = float.NaN;
            height = float.NaN;
            return [];
        }

        GeometryExtensions.GetSize(points, out width, out height);
        minEdgeSize = MathF.Min(width, height);

        Array.Sort(points, CompareByX);

        int index1 = 0;
        int index2 = 1;
        int index3 = 2;
        int index4 = 3;

        if (points[1].Y > points[0].Y)
        {
            index1 = 0;
            index4 = 1;
        }
        else
        {
            index1 = 1;
            index4 = 0;
        }

        if (points[3].Y > points[2].Y)
        {
            index2 = 2;
            index3 = 3;
        }
        else
        {
            index2 = 3;
            index3 = 2;
        }

        return [points[index1], points[index2], points[index3], points[index4]];
    }

    public static int CompareByX(SKPoint left, SKPoint right)
    {
        if (left.X > right.X)
        {
            return 1;
        }

        if (left.X == right.X)
        {
            return 0;
        }

        return -1;
    }

    /// <summary>
    /// Exact scanline polygon fill directly over the float probability map (zero Skia allocations).
    /// </summary>
    private static double GetScoreFast(SKPoint[] contour, ReadOnlySpan<float> predData, int cols, int rows)
    {
        int n = contour.Length;
        if (n < 3) return 0;

        float minYf = float.MaxValue, maxYf = float.MinValue;
        for (int i = 0; i < n; i++)
        {
            float y = contour[i].Y;
            if (y < minYf) minYf = y;
            if (y > maxYf) maxYf = y;
        }

        int yStart = Math.Clamp((int)MathF.Floor(minYf), 0, rows - 1);
        int yEnd = Math.Clamp((int)MathF.Ceiling(maxYf), 0, rows - 1);

        Span<float> xs = n <= 64 ? stackalloc float[64] : new float[n];
        double sum = 0;
        int count = 0;

        for (int y = yStart; y <= yEnd; y++)
        {
            float scanY = y + 0.5f;
            int nodes = 0;
            for (int i = 0, j = n - 1; i < n; j = i++)
            {
                float yi = contour[i].Y;
                float yj = contour[j].Y;
                if ((yi <= scanY && yj > scanY) || (yj <= scanY && yi > scanY))
                {
                    float xi = contour[i].X;
                    float xj = contour[j].X;
                    xs[nodes++] = xi + (scanY - yi) * (xj - xi) / (yj - yi);
                }
            }

            if (nodes < 2) continue;

            // Insertion sort (almost always 2 nodes for convex/text contours)
            for (int a = 1; a < nodes; a++)
            {
                float key = xs[a];
                int b = a - 1;
                while (b >= 0 && xs[b] > key)
                {
                    xs[b + 1] = xs[b];
                    b--;
                }
                xs[b + 1] = key;
            }

            int rowOffset = y * cols;
            for (int k = 0; k + 1 < nodes; k += 2)
            {
                int x0 = Math.Clamp((int)MathF.Ceiling(xs[k] - 0.5f), 0, cols - 1);
                int x1 = Math.Clamp((int)MathF.Floor(xs[k + 1] - 0.5f), 0, cols - 1);
                for (int x = x0; x <= x1; x++)
                {
                    sum += predData[rowOffset + x];
                    count++;
                }
            }
        }

        return count == 0 ? 0 : sum / count;
    }

    private static SKPoint[]? Unclip(SKPoint[] box, float width, float height, float unclipRatio)
    {
        if (float.IsNaN(width) || float.IsNaN(height))
        {
            return null;
        }

        if (height < 1.001 && width < 1.001)
        {
            return null;
        }

        var theClipperPts = new Path64(box.Length);
        for (int i = 0; i < box.Length; ++i)
        {
            theClipperPts.Add(new Point64(box[i].X, box[i].Y));
        }

        float area = MathF.Abs(SignedPolygonArea(box));
        double length = LengthOfPoints(box);
        double distance = area * unclipRatio / length;

        var co = new ClipperOffset();
        co.AddPath(theClipperPts, JoinType.Round, EndType.Polygon);
        var solution = new Paths64();
        co.Execute(distance, solution);
        if (solution.Count == 0)
        {
            return null;
        }

        var unclipped = solution[0];

        var retPts = new SKPoint[unclipped.Count];
        for (int i = 0; i < unclipped.Count; ++i)
        {
            var ip = unclipped[i];
            retPts[i] = new SKPoint((int)ip.X, (int)ip.Y);
        }

        return retPts;
    }

    private static float SignedPolygonArea(SKPoint[] points)
    {
        // Get the areas.
        float area = 0;
        for (int i = 0; i < points.Length - 1; i++)
        {
            area +=
                (points[i + 1].X - points[i].X) *
                (points[i + 1].Y + points[i].Y) / 2;
        }

        area +=
            (points[0].X - points[points.Length - 1].X) *
            (points[0].Y + points[points.Length - 1].Y) / 2;

        return area;
    }

    private static double LengthOfPoints(SKPoint[] box)
    {
        double length = 0;

        SKPoint pt = box[0];
        double x0 = pt.X;
        double y0 = pt.Y;

        for (int idx = 1; idx < box.Length; idx++)
        {
            SKPoint pts = box[idx];
            double x1 = pts.X;
            double y1 = pts.Y;
            double dx = x1 - x0;
            double dy = y1 - y0;

            length += Math.Sqrt(dx * dx + dy * dy);

            x0 = x1;
            y0 = y1;
        }

        // Compute distance from last point to first point (closed loop)
        var dxL = pt.X - x0;
        var dyL = pt.Y - y0;
        length += Math.Sqrt(dxL * dxL + dyL * dyL);

        return length;
    }

    public void Dispose()
    {
        // Null when InitModel was never reached: the models are loaded separately from
        // construction, so a caller whose load failed still disposes a half-built instance.
        _dbNet?.Dispose();
    }
}
