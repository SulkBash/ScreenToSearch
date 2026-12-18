// Apache-2.0 license
// Adapted from RapidAI / RapidOCR
// https://github.com/RapidAI/RapidOCR/blob/92aec2c1234597fa9c3c270efd2600c83feecd8d/dotnet/RapidOcrOnnxCs/OcrLib/CrnnNet.cs

using System.Buffers;
using System.Numerics;
using System.Runtime.CompilerServices;
using System.Runtime.ExceptionServices;
using System.Runtime.InteropServices;
using System.Text;
using Microsoft.ML.OnnxRuntime;
using Microsoft.ML.OnnxRuntime.Tensors;
using SkiaSharp;

namespace RapidOcrNet;

public sealed class TextRecognizer : IDisposable
{
    private static readonly float[] MeanValues = [127.5F, 127.5F, 127.5F];
    private static readonly float[] NormValues = [1.0F / 127.5F, 1.0F / 127.5F, 1.0F / 127.5F];
    private static readonly float[] NormLut = OcrUtils.BuildNormLut(MeanValues, NormValues);
    private const int CrnnDstHeight = 48;
    private const int RecBatchSize = 6;
    private const float MaxBatchRatioSpread = 1.85f;

    private InferenceSession _crnnNet = null!;
    private string[] _keys = null!;
    private string _inputName = "";

    public void InitModel(string path, string keysPath, SessionOptions op)
    {
        if (!File.Exists(path))
        {
            throw new FileNotFoundException($"Recognizer model file does not exist: '{path}'.");
        }

        if (!File.Exists(keysPath))
        {
            throw new FileNotFoundException($"Recognizer keys file does not exist: '{keysPath}'.");
        }

        _crnnNet = new InferenceSession(path, op);
        _inputName = _crnnNet.InputMetadata.Keys.First();
        _keys = InitKeys(keysPath);
    }

    public void InitModel(string path, string keysPath, int numThread)
    {
        using var sessionOptions = RapidOcr.GetDefaultSessionOptions(numThread);
        InitModel(path, keysPath, sessionOptions);
    }

    private static string[] InitKeys(string path)
    {
        using (var sr = new StreamReader(path, Encoding.UTF8))
        {
            List<string> keys = ["#"];

            while (sr.ReadLine() is { } line)
            {
                keys.Add(line);
            }

            keys.Add(" ");
            System.Diagnostics.Debug.WriteLine($"keys Size = {keys.Count}");

            return keys.ToArray();
        }
    }

    /// <summary>
    /// Recognizes every crop on the calling thread, one after another. Equivalent to
    /// <see cref="GetTextLines(SKBitmap[], int, IProgress{ValueTuple{int, int}}, CancellationToken)"/>
    /// with a degree of parallelism of 1.
    /// </summary>
    /// <param name="partImages">Cropped text-line images, in detection order.</param>
    /// <param name="progress">Reported after each crop as (recognised, total). Recognition is the long pole of a page and
    /// its cost is per line, so this is the only stage where a caller can show real movement.</param>
    /// <param name="cancellationToken">Observed between crops and, via <see cref="RunOptions.Terminate"/>, within each crop's own
    /// inference. A caller abandoning a page stops inside the line being recognised rather than after it.</param>
    public TextLine[] GetTextLines(SKBitmap[] partImages,
        IProgress<(int Completed, int Total)>? progress = null,
        CancellationToken cancellationToken = default)
    {
        return GetTextLines(partImages, 1, progress, cancellationToken);
    }

    /// <summary>
    /// Recognizes every crop, optionally running several inferences concurrently.
    /// </summary>
    /// <remarks>
    /// Concurrency changes timing only, never what a caller sees: results stay in detection
    /// order, and a crop that fails throws as itself rather than inside the
    /// <see cref="AggregateException"/> <see cref="Parallel.For(int, int, Action{int})"/> would
    /// otherwise raise. Where several crops fail, the first one observed is the one that
    /// surfaces, as on the serial path — which never reaches the crops after the first throw.
    /// </remarks>
    /// <param name="partImages">Cropped text-line images, in detection order. Results come back
    /// in that order however the work is scheduled.</param>
    /// <param name="maxDegreeOfParallelism">Concurrent inferences. 1 runs everything on the
    /// calling thread, as this class always has, and is what the overload without this
    /// parameter does. -1 lets the thread pool decide. Every other value — 0, and anything
    /// below -1 — throws rather than being coerced, so a miscomputed degree surfaces here
    /// instead of silently running unbounded.</param>
    /// <param name="progress">Reported as (recognised, total), once per crop, counting 1..total
    /// in order. With concurrency the crops behind those numbers do not complete in order, so
    /// treat the count as a count rather than an index. Reports are serialized to keep them
    /// ordered, so a handler that blocks holds up the crops queued behind it; and they arrive on
    /// worker threads, so one that touches UI state directly must marshal —
    /// <see cref="Progress{T}"/> already does both cheaply.</param>
    /// <param name="cancellationToken">Observed between crops and, via
    /// <see cref="RunOptions.Terminate"/>, within each crop's own inference.</param>
    /// <exception cref="ArgumentOutOfRangeException">
    /// <paramref name="maxDegreeOfParallelism"/> is 0 or less than -1.
    /// </exception>
    /// <exception cref="OperationCanceledException">
    /// <paramref name="cancellationToken"/> was cancelled.
    /// </exception>
    public TextLine[] GetTextLines(SKBitmap[] partImages, int maxDegreeOfParallelism,
        IProgress<(int Completed, int Total)>? progress = null,
        CancellationToken cancellationToken = default)
    {
        ArgumentOutOfRangeException.ThrowIfZero(maxDegreeOfParallelism, nameof(maxDegreeOfParallelism));
        ArgumentOutOfRangeException.ThrowIfLessThan(maxDegreeOfParallelism, -1, nameof(maxDegreeOfParallelism));

        if (partImages.Length == 0)
        {
            return [];
        }

        if (partImages.Length == 1)
        {
            cancellationToken.ThrowIfCancellationRequested();
            var single = GetTextLine(partImages[0], cancellationToken);
            progress?.Report((1, 1));
            return [single];
        }

        if (maxDegreeOfParallelism != 1 && partImages.Length > 1)
        {
            // Longest-Processing-Time-First (LPT) parallel scheduling with batch-1 per worker:
            // widest text lines start first so no single straggler holds up completion,
            // zero right-padding waste, and zero intra-op thread-barrier overhead when session uses 1 thread.
            int n = partImages.Length;
            var order = new int[n];
            var widths = new float[n];
            for (int i = 0; i < n; i++)
            {
                order[i] = i;
                widths[i] = partImages[i].Width / (float)Math.Max(1, partImages[i].Height);
            }
            Array.Sort(order, (a, b) => widths[b].CompareTo(widths[a]));

            var textLinesP = new TextLine[n];
            int nextIndex = -1;
            int completed = 0;
            object progressLock = new();
            int workerCount = maxDegreeOfParallelism < 0
                ? Math.Min(Environment.ProcessorCount, n)
                : Math.Min(maxDegreeOfParallelism, n);

            var parallelOptions = new ParallelOptions
            {
                MaxDegreeOfParallelism = workerCount,
                CancellationToken = cancellationToken
            };

            try
            {
                Parallel.For(0, workerCount, parallelOptions, _ =>
                {
                    while (true)
                    {
                        cancellationToken.ThrowIfCancellationRequested();
                        int slot = Interlocked.Increment(ref nextIndex);
                        if (slot >= n) break;
                        int originalIdx = order[slot];
                        textLinesP[originalIdx] = GetTextLine(partImages[originalIdx], cancellationToken);
                        if (progress is not null)
                        {
                            lock (progressLock)
                            {
                                progress.Report((++completed, n));
                            }
                        }
                    }
                });
            }
            catch (AggregateException ex) when (ex.InnerExceptions.Count > 0)
            {
                ExceptionDispatchInfo.Capture(ex.InnerExceptions[0]).Throw();
                throw;
            }

            return textLinesP;
        }

        // Serial path (maxDegreeOfParallelism == 1): width-sorted dynamic batching.
        int countAll = partImages.Length;
        var serialOrder = new int[countAll];
        var ratios = new float[countAll];
        for (int i = 0; i < countAll; i++)
        {
            serialOrder[i] = i;
            ratios[i] = partImages[i].Width / (float)Math.Max(1, partImages[i].Height);
        }
        Array.Sort(serialOrder, (a, b) => ratios[a].CompareTo(ratios[b]));

        var textLines = new TextLine[countAll];
        int done = 0;
        int idx = 0;
        while (idx < countAll)
        {
            cancellationToken.ThrowIfCancellationRequested();
            float baseRatio = ratios[serialOrder[idx]];
            int count = 1;
            while (count < RecBatchSize && idx + count < countAll)
            {
                float nextRatio = ratios[serialOrder[idx + count]];
                if (nextRatio > baseRatio * MaxBatchRatioSpread && nextRatio > 2.5f)
                    break;
                count++;
            }
            RecognizeBatch(partImages, serialOrder, idx, count, textLines, cancellationToken);
            idx += count;
            done += count;
            progress?.Report((done, countAll));
        }

        return textLines;
    }

    private void RecognizeBatch(SKBitmap[] partImages, int[] order, int start, int count,
        TextLine[] output, CancellationToken cancellationToken)
    {
        if (count == 1)
        {
            int originalIdx = order[start];
            output[originalIdx] = GetTextLine(partImages[originalIdx], cancellationToken);
            return;
        }

        var sw = ValueStopwatch.StartNew();
        Span<int> resizedWidths = stackalloc int[count];
        int batchWidth = 1;
        for (int b = 0; b < count; b++)
        {
            var img = partImages[order[start + b]];
            float scale = CrnnDstHeight / (float)Math.Max(1, img.Height);
            int w = Math.Max(1, (int)MathF.Ceiling(img.Width * scale));
            resizedWidths[b] = w;
            if (w > batchWidth) batchWidth = w;
        }

        int channelStride = CrnnDstHeight * batchWidth;
        int sampleStride = 3 * channelStride;
        int totalFloats = count * sampleStride;
        float[] buffer = ArrayPool<float>.Shared.Rent(totalFloats);
        try
        {
            // Zero-fill right-padded regions (0.0 corresponds to neutral 127.5 after normalization).
            Array.Clear(buffer, 0, totalFloats);

            for (int b = 0; b < count; b++)
            {
                var img = partImages[order[start + b]];
                int w = resizedWidths[b];
                Span<float> sampleSpan = buffer.AsSpan(b * sampleStride, sampleStride);
                if (img.Width == w && img.Height == CrnnDstHeight)
                {
                    OcrUtils.FillNormalizedPlanar(img, sampleSpan, batchWidth, channelStride, NormLut);
                }
                else
                {
                    using var resized = img.Resize(new SKSizeI(w, CrnnDstHeight), OcrUtils.NetworkSampling);
                    OcrUtils.FillNormalizedPlanar(resized, sampleSpan, batchWidth, channelStride, NormLut);
                }
            }

            var inputTensor = new DenseTensor<float>(buffer.AsMemory(0, totalFloats), [count, 3, CrnnDstHeight, batchWidth]);
            IReadOnlyCollection<NamedOnnxValue> inputs =
            [
                NamedOnnxValue.CreateFromTensor(_inputName, inputTensor)
            ];

            using var results = OrtRun.Run(_crnnNet, inputs, cancellationToken);
            var outTensor = results[0].AsTensor<float>();
            var dims = outTensor.Dimensions;
            int timesteps = dims[1];
            int vocabSize = dims[2];
            ReadOnlySpan<float> outSpan = outTensor is DenseTensor<float> dense ? dense.Buffer.Span : outTensor.ToArray();
            float elapsedMs = (float)sw.ElapsedMilliseconds;
            int batchRowStride = timesteps * vocabSize;

            for (int b = 0; b < count; b++)
            {
                float effectiveCols = Math.Max(1f, timesteps * (resizedWidths[b] / (float)batchWidth));
                var tl = ScoreToTextLine(outSpan.Slice(b * batchRowStride, batchRowStride), timesteps, vocabSize, effectiveCols);
                tl.Time = elapsedMs;
                output[order[start + b]] = tl;
            }
        }
        catch (Exception ex) when (ex is not OperationCanceledException)
        {
            System.Diagnostics.Debug.WriteLine(ex.Message + ex.StackTrace);
            float elapsedMs = (float)sw.ElapsedMilliseconds;
            for (int b = 0; b < count; b++)
            {
                output[order[start + b]] = new TextLine { Time = elapsedMs };
            }
        }
        finally
        {
            ArrayPool<float>.Shared.Return(buffer);
        }
    }

    public TextLine GetTextLine(SKBitmap partImage, CancellationToken cancellationToken = default)
    {
        var sw = ValueStopwatch.StartNew();
        float scale = CrnnDstHeight / (float)Math.Max(1, partImage.Height);
        int dstWidth = Math.Max(1, (int)(partImage.Width * scale));
        int channelStride = CrnnDstHeight * dstWidth;
        int totalFloats = 3 * channelStride;
        float[] buffer = ArrayPool<float>.Shared.Rent(totalFloats);
        try
        {
            if (partImage.Width == dstWidth && partImage.Height == CrnnDstHeight)
            {
                OcrUtils.FillNormalizedPlanar(partImage, buffer.AsSpan(0, totalFloats), dstWidth, channelStride, NormLut);
            }
            else
            {
                using SKBitmap srcResize = partImage.Resize(new SKSizeI(dstWidth, CrnnDstHeight), OcrUtils.NetworkSampling);
                OcrUtils.FillNormalizedPlanar(srcResize, buffer.AsSpan(0, totalFloats), dstWidth, channelStride, NormLut);
            }

            var inputTensors = new DenseTensor<float>(buffer.AsMemory(0, totalFloats), [1, 3, CrnnDstHeight, dstWidth]);
            IReadOnlyCollection<NamedOnnxValue> inputs =
            [
                NamedOnnxValue.CreateFromTensor(_inputName, inputTensors)
            ];

            using var results = OrtRun.Run(_crnnNet, inputs, cancellationToken);
            var outTensor = results[0].AsTensor<float>();
            var dims = outTensor.Dimensions;
            int timesteps = dims[1];
            int vocabSize = dims[2];
            ReadOnlySpan<float> outSpan = outTensor is DenseTensor<float> dense ? dense.Buffer.Span : outTensor.ToArray();
            var tl = ScoreToTextLine(outSpan, timesteps, vocabSize, timesteps);
            tl.Time = (float)sw.ElapsedMilliseconds;
            return tl;
        }
        catch (Exception ex) when (ex is not OperationCanceledException)
        {
            System.Diagnostics.Debug.WriteLine(ex.Message + ex.StackTrace);
        }
        finally
        {
            ArrayPool<float>.Shared.Return(buffer);
        }

        return new TextLine() { Time = (float)sw.ElapsedMilliseconds };
    }

    private TextLine ScoreToTextLine(ReadOnlySpan<float> span, int h, int w, float effectiveCols)
    {
        int lastIndex = 0;
        var scores = new List<float>(Math.Min(h, 64));
        var chars = new List<string>(Math.Min(h, 64));
        var cols = new List<int>(Math.Min(h, 64));
        int keysLength = _keys.Length;
        int validCols = (int)MathF.Ceiling(effectiveCols);
        if (validCols > h) validCols = h;

        for (int i = 0; i < validCols; i++)
        {
            int maxIndex = ArgMaxSimd(span.Slice(i * w, w), out float maxValue);

            if (maxIndex > 0 && maxIndex < keysLength && !(i > 0 && maxIndex == lastIndex))
            {
                scores.Add(maxValue);
                chars.Add(_keys[maxIndex]);
                cols.Add(i);
            }

            lastIndex = maxIndex;
        }

        return new TextLine
        {
            Chars = chars.ToArray(),
            CharScores = scores.ToArray(),
            CharCols = cols.ToArray(),
            ColCount = h,
            LineTxtLen = effectiveCols
        };
    }

    /// <summary>
    /// Vectorized argmax over the recognizer vocabulary (~6,600 classes per timestep).
    /// Uses AVX2/SIMD lanes to find the winning block, then locates the exact lane.
    /// </summary>
    [MethodImpl(MethodImplOptions.AggressiveInlining)]
    private static int ArgMaxSimd(ReadOnlySpan<float> row, out float maxValue)
    {
        int len = row.Length;
        int vecSize = Vector<float>.Count;
        int j = 0;
        float bestVal = float.NegativeInfinity;
        int bestIdx = 0;

        if (Vector.IsHardwareAccelerated && len >= vecSize)
        {
            ref float baseRef = ref MemoryMarshal.GetReference(row);
            var maxVec = new Vector<float>(float.NegativeInfinity);
            int limit = len - vecSize;
            for (; j <= limit; j += vecSize)
            {
                var v = Unsafe.ReadUnaligned<Vector<float>>(ref Unsafe.As<float, byte>(ref Unsafe.Add(ref baseRef, j)));
                maxVec = Vector.Max(maxVec, v);
            }

            // Reduce horizontal max across vector lanes
            for (int lane = 0; lane < vecSize; lane++)
            {
                if (maxVec[lane] > bestVal) bestVal = maxVec[lane];
            }

            // Find the exact first index achieving bestVal (fast vectorized equality check)
            var targetVec = new Vector<float>(bestVal);
            for (int k = 0; k <= limit; k += vecSize)
            {
                var v = Unsafe.ReadUnaligned<Vector<float>>(ref Unsafe.As<float, byte>(ref Unsafe.Add(ref baseRef, k)));
                if (Vector.EqualsAny(v, targetVec))
                {
                    for (int lane = 0; lane < vecSize; lane++)
                    {
                        if (Unsafe.Add(ref baseRef, k + lane) == bestVal)
                        {
                            bestIdx = k + lane;
                            goto Tail;
                        }
                    }
                }
            }
        }

    Tail:
        for (; j < len; j++)
        {
            float v = row[j];
            if (v > bestVal)
            {
                bestVal = v;
                bestIdx = j;
            }
        }

        maxValue = bestVal;
        return bestIdx;
    }

    public void Dispose()
    {
        // Null when InitModel was never reached: the models are loaded separately from
        // construction, so a caller whose load failed still disposes a half-built instance.
        _crnnNet?.Dispose();
    }
}
