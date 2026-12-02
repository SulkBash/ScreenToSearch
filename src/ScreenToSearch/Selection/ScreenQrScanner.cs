using System.Drawing;
using System.IO;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using ZXingCpp;

namespace screen_to_search;

internal sealed record QrCodeTarget(Rectangle Bounds, string Text);

internal static class ScreenQrScanner
{
    public static QrCodeTarget[] FindCodes(byte[] png, CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        using var stream = new MemoryStream(png);
        var frame = BitmapDecoder.Create(stream, BitmapCreateOptions.None, BitmapCacheOption.OnLoad).Frames[0];
        var gray = new FormatConvertedBitmap(frame, PixelFormats.Gray8, null, 0);
        var pixels = new byte[gray.PixelWidth * gray.PixelHeight];
        gray.CopyPixels(pixels, gray.PixelWidth, 0);
        var frameBounds = new Rectangle(0, 0, gray.PixelWidth, gray.PixelHeight);
        using var reader = new BarcodeReader { Formats = BarcodeFormat.QRCode, TextMode = TextMode.Plain };
        var targets = new List<QrCodeTarget>();

        cancellationToken.ThrowIfCancellationRequested();
        foreach (var code in reader.Read(pixels, gray.PixelWidth, gray.PixelHeight, ImageFormat.Lum))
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
