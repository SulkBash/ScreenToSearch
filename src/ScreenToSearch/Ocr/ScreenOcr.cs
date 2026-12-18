using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;

namespace screen_to_search;

internal static class ScreenOcr
{
    private static readonly ScreenOcrPipeline Ocr = new();

    public static Task<OcrDocument> RecognizeAsync(Rectangle area)
    {
        var width = area.Width;
        var height = area.Height;
        var stride = width * 4;
        var raw = new byte[height * stride];
        using var bitmap = new Bitmap(width, height, PixelFormat.Format32bppRgb);
        using (var graphics = Graphics.FromImage(bitmap))
            graphics.CopyFromScreen(area.Location, Point.Empty, area.Size);
        var data = bitmap.LockBits(new Rectangle(0, 0, width, height), ImageLockMode.ReadOnly, PixelFormat.Format32bppRgb);
        try
        {
            if (data.Stride == stride)
                Marshal.Copy(data.Scan0, raw, 0, raw.Length);
            else
                for (var y = 0; y < height; y++)
                    Marshal.Copy(data.Scan0 + y * data.Stride, raw, y * stride, stride);
        }
        finally { bitmap.UnlockBits(data); }
        return Ocr.RecognizeRawAsync(raw, width, height, stride);
    }
}
