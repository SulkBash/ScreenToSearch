using System.Drawing;
using System.IO;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using ZXing;
using ZXing.Common;
using ZXing.Multi.QrCode;
using ZXing.QrCode;
using ZXing.QrCode.Internal;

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
        var source = new RGBLuminanceSource(pixels, gray.PixelWidth, gray.PixelHeight,
            RGBLuminanceSource.BitmapFormat.Gray8);
        var frameBounds = new Rectangle(0, 0, gray.PixelWidth, gray.PixelHeight);
        var hints = new Dictionary<DecodeHintType, object> { [DecodeHintType.TRY_HARDER] = true };
        var targets = new List<QrCodeTarget>();

        foreach (var polarity in new[] { source, source.invert() })
        {
            cancellationToken.ThrowIfCancellationRequested();
            var image = new BinaryBitmap(new HybridBinarizer(polarity));
            var results = new QRCodeMultiReader().decodeMultiple(image, hints);
            if (results is not { Length: > 0 } && new QRCodeReader().decode(image, hints) is { } single)
                results = [single];
            foreach (var result in results ?? [])
            {
                if (string.IsNullOrEmpty(result.Text) || result.ResultPoints is not { Length: >= 3 } points)
                    continue;
                var bounds = GetBounds(points, frameBounds);
                if (bounds.Width > 0 && bounds.Height > 0)
                    targets.Add(new QrCodeTarget(bounds, result.Text));
            }
        }

        return targets.Distinct().OrderBy(target => target.Bounds.Top).ThenBy(target => target.Bounds.Left).ToArray();
    }

    private static Rectangle GetBounds(ResultPoint[] points, Rectangle frame)
    {
        // ZXing reports the three finder centers in bottom-left, top-left, top-right order.
        var bottomLeft = points[0];
        var topLeft = points[1];
        var topRight = points[2];
        var bottomRight = new ResultPoint(bottomLeft.X + topRight.X - topLeft.X,
            bottomLeft.Y + topRight.Y - topLeft.Y);
        ResultPoint[] corners = [bottomLeft, topLeft, topRight, bottomRight];
        // Include the finder edges and some of the quiet zone outside the code.
        var module = corners.OfType<FinderPattern>().Select(point => point.EstimatedModuleSize)
            .DefaultIfEmpty(1).Average();
        var padding = (int)Math.Ceiling(6 * module);
        var bounds = Rectangle.FromLTRB((int)Math.Floor(corners.Min(point => point.X)) - padding,
            (int)Math.Floor(corners.Min(point => point.Y)) - padding,
            (int)Math.Ceiling(corners.Max(point => point.X)) + padding,
            (int)Math.Ceiling(corners.Max(point => point.Y)) + padding);
        return Rectangle.Intersect(bounds, frame);
    }
}
