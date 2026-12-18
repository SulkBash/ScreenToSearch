using System.Drawing;

namespace screen_to_search;

internal sealed class ScreenOcrPipeline
{
    private readonly NeuralOcrService _neural = new();

    public Task<OcrDocument> RecognizeAsync(byte[] image,
        CancellationToken cancellationToken = default, Point? focusPoint = null,
        Action<OcrDocument>? onPartial = null) =>
        _neural.RecognizeAsync(image, cancellationToken, maxSide: 2048, includeCharacters: true,
            focusPoint: focusPoint, onPartial: onPartial);

    public Task<OcrDocument> RecognizeRawAsync(byte[] bgraPixels, int width, int height, int stride,
        CancellationToken cancellationToken = default, Point? focusPoint = null,
        Action<OcrDocument>? onPartial = null) =>
        _neural.RecognizeRawAsync(bgraPixels, width, height, stride, cancellationToken, maxSide: 2048,
            includeCharacters: true, focusPoint: focusPoint, onPartial: onPartial);
}
