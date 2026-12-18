using System.Drawing;

namespace screen_to_search;

internal static class ScreenOcr
{
    private static readonly ScreenOcrPipeline Ocr = new();

    public static Task<OcrDocument> RecognizeAsync(Rectangle area)
    {
        var (raw, width, height, stride) = MonitorCaptureService.CaptureRawRegion(area);
        return Ocr.RecognizeRawAsync(raw, width, height, stride);
    }
}
