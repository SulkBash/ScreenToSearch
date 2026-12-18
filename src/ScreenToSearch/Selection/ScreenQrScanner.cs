using System.Buffers;
using System.Drawing;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using SkiaSharp;
using ZXingCpp;

namespace screen_to_search;

internal sealed record QrCodeTarget(Rectangle Bounds, string Text);

internal static class ScreenQrScanner
{
    public static QrCodeTarget[] FindCodes(byte[] png, CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        using var bitmap = SKBitmap.Decode(png);
        if (bitmap is null) return [];
        return FindCodes(bitmap.GetPixelSpan(), bitmap.Width, bitmap.Height, bitmap.RowBytes,
            bitmap.ColorType == SKColorType.Rgba8888, cancellationToken);
    }

    public static QrCodeTarget[] FindCodes(byte[] rawBgra, int width, int height, int stride,
        CancellationToken cancellationToken) =>
        FindCodes(rawBgra.AsSpan(), width, height, stride, isRgba: false, cancellationToken);

    private static QrCodeTarget[] FindCodes(ReadOnlySpan<byte> pixels, int width, int height, int stride,
        bool isRgba, CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        var pixelCount = width * height;
        var grayPool = ArrayPool<byte>.Shared.Rent(pixelCount);
        try
        {
            ConvertToLuma(pixels, grayPool.AsSpan(0, pixelCount), width, height, stride, isRgba);
            var frameBounds = new Rectangle(0, 0, width, height);
            using var reader = new BarcodeReader { Formats = BarcodeFormat.QRCode, TextMode = TextMode.Plain };
            var targets = new List<QrCodeTarget>();

            cancellationToken.ThrowIfCancellationRequested();
            foreach (var code in reader.Read(grayPool, width, height, ImageFormat.Lum))
            {
                using var decoded = code;
                var text = decoded.Text;
                if (string.IsNullOrEmpty(text)) continue;
                var bounds = GetBounds(decoded.Position, frameBounds);
                if (bounds.Width > 0 && bounds.Height > 0)
                    targets.Add(new QrCodeTarget(bounds, text));
            }

            cancellationToken.ThrowIfCancellationRequested();
            return targets.Distinct().OrderBy(target => target.Bounds.Top).ThenBy(target => target.Bounds.Left).ToArray();
        }
        finally
        {
            ArrayPool<byte>.Shared.Return(grayPool);
        }
    }

    private static void ConvertToLuma(ReadOnlySpan<byte> src, Span<byte> dst, int width, int height, int stride, bool isRgba)
    {
        ref byte srcBase = ref MemoryMarshal.GetReference(src);
        ref byte dstBase = ref MemoryMarshal.GetReference(dst);
        int bOffset = isRgba ? 2 : 0;
        int rOffset = isRgba ? 0 : 2;
        for (int y = 0; y < height; y++)
        {
            ref byte rowSrc = ref Unsafe.Add(ref srcBase, y * stride);
            ref byte rowDst = ref Unsafe.Add(ref dstBase, y * width);
            for (int x = 0; x < width; x++)
            {
                int px = x << 2;
                int b = Unsafe.Add(ref rowSrc, px + bOffset);
                int g = Unsafe.Add(ref rowSrc, px + 1);
                int r = Unsafe.Add(ref rowSrc, px + rOffset);
                Unsafe.Add(ref rowDst, x) = (byte)((29 * b + 150 * g + 77 * r) >> 8);
            }
        }
    }

    private static Rectangle GetBounds(Position position, Rectangle frame)
    {
        PointI[] corners = [position.TopLeft, position.TopRight, position.BottomLeft, position.BottomRight];
        var bounds = Rectangle.FromLTRB(corners.Min(point => point.X), corners.Min(point => point.Y),
            corners.Max(point => point.X), corners.Max(point => point.Y));
        if (bounds.Width <= 0 || bounds.Height <= 0) return Rectangle.Empty;
        // Leave some of the quiet zone visible around the decoded symbol.
        var padding = Math.Max(4, Math.Min(bounds.Width, bounds.Height) / 20);
        bounds.Inflate(padding, padding);
        return Rectangle.Intersect(bounds, frame);
    }
}
