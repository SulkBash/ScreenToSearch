namespace screen_to_search;

internal sealed class ScreenOcrPipeline
{
    private readonly NeuralOcrService _neural = new();

    public Task<OcrDocument> RecognizeAsync(byte[] image,
        CancellationToken cancellationToken = default) =>
        _neural.RecognizeAsync(image, cancellationToken, maxSide: 2048, includeCharacters: true);

    public Task<OcrDocument> RecognizeRawAsync(byte[] bgraPixels, int width, int height, int stride,
        CancellationToken cancellationToken = default) =>
        _neural.RecognizeRawAsync(bgraPixels, width, height, stride, cancellationToken, maxSide: 2048, includeCharacters: true);
}
