using System.IO;
using System.Runtime.InteropServices;
using Microsoft.ML.OnnxRuntime;
using RapidOcrNet;
using SkiaSharp;

namespace screen_to_search;

internal sealed class NeuralOcrService
{
    private static readonly SemaphoreSlim Gate = new(1, 1);
    private static RapidOcr? _engine;
    private static readonly TimeSpan IdleTimeout = TimeSpan.FromSeconds(60);
    // One wake-up after the last request, rather than a recurring background poll.
    private static readonly System.Threading.Timer IdleTimer = new(
        _ => ReleaseIdleEngine(), null, Timeout.InfiniteTimeSpan, Timeout.InfiniteTimeSpan);

    private static void ReleaseIdleEngine()
    {
        // Recognition owns the same gate, so a timer can never dispose an engine in use.
        if (!Gate.Wait(0)) return;
        try
        {
            // A callback already queued before a new request may arrive late.
            var remaining = IdleTimeout - TimeSpan.FromMilliseconds(Environment.TickCount64 - _lastUse);
            if (remaining > TimeSpan.Zero)
            {
                IdleTimer.Change(remaining, Timeout.InfiniteTimeSpan);
                return;
            }
            _engine?.Dispose();
            _engine = null;
        }
        finally { Gate.Release(); }
    }

    internal static float LastDbNetMs { get; private set; }
    internal static float LastDetectMs { get; private set; }
    internal static int LastBlockCount { get; private set; }

    private static long _lastUse;

    public async Task<OcrDocument> RecognizeAsync(byte[] image, CancellationToken cancellationToken = default,
        int maxSide = 0, bool includeCharacters = false)
    {
        await Gate.WaitAsync(cancellationToken).ConfigureAwait(false);
        IdleTimer.Change(Timeout.InfiniteTimeSpan, Timeout.InfiniteTimeSpan);
        try
        {
            // Run initialization, decoding, and inference on one background thread (no nested Task.Run).
            return await Task.Run(() =>
            {
                cancellationToken.ThrowIfCancellationRequested();
                var engine = GetEngine();
                using var bitmap = SKBitmap.Decode(image)
                    ?? throw new InvalidOperationException("The OCR image could not be decoded.");
                return RecognizeBitmap(engine, bitmap, maxSide, includeCharacters, cancellationToken);
            }, cancellationToken).ConfigureAwait(false);
        }
        finally
        {
            _lastUse = Environment.TickCount64;
            IdleTimer.Change(IdleTimeout, Timeout.InfiniteTimeSpan);
            Gate.Release();
        }
    }

    public async Task<OcrDocument> RecognizeRawAsync(byte[] bgraPixels, int width, int height, int stride,
        CancellationToken cancellationToken = default, int maxSide = 0, bool includeCharacters = false)
    {
        await Gate.WaitAsync(cancellationToken).ConfigureAwait(false);
        IdleTimer.Change(Timeout.InfiniteTimeSpan, Timeout.InfiniteTimeSpan);
        try
        {
            return await Task.Run(() =>
            {
                cancellationToken.ThrowIfCancellationRequested();
                var engine = GetEngine();
                var handle = GCHandle.Alloc(bgraPixels, GCHandleType.Pinned);
                try
                {
                    using var bitmap = new SKBitmap();
                    var info = new SKImageInfo(width, height, SKColorType.Bgra8888, SKAlphaType.Opaque);
                    if (!bitmap.InstallPixels(info, handle.AddrOfPinnedObject(), stride))
                        throw new InvalidOperationException("Could not wrap raw capture pixels for OCR.");
                    return RecognizeBitmap(engine, bitmap, maxSide, includeCharacters, cancellationToken);
                }
                finally
                {
                    handle.Free();
                }
            }, cancellationToken).ConfigureAwait(false);
        }
        finally
        {
            _lastUse = Environment.TickCount64;
            IdleTimer.Change(IdleTimeout, Timeout.InfiniteTimeSpan);
            Gate.Release();
        }
    }

    private static OcrDocument RecognizeBitmap(RapidOcr engine, SKBitmap bitmap, int maxSide, bool includeCharacters,
        CancellationToken cancellationToken)
    {
        var options = RapidOcrOptions.PPOCRv6 with
        {
            ReturnWordBox = true,
            ReturnWordCharacters = includeCharacters,
            RecMaxDegreeOfParallelism = Math.Clamp(Environment.ProcessorCount / 2, 1, 8)
        };
        if (maxSide > 0) options = options with { ImgResize = maxSide };
        var result = engine.Detect(bitmap, options, null, cancellationToken);
        LastDbNetMs = result.DbNetTime;
        LastDetectMs = result.DetectTime;
        LastBlockCount = result.TextBlocks.Length;
        var lines = new List<OcrLine>();
        foreach (var block in result.TextBlocks)
        {
            var words = new List<OcrWord>();
            var wordResults = block.WordResults?.Where(word => !string.IsNullOrWhiteSpace(word.Text)
                && word.Score >= 0.3f).ToArray();
            var spaces = wordResults is null ? [] : OcrText.SpacesFromLine(block.Text,
                wordResults.Select(word => word.Text).ToArray());
            if (block.WordResults is not null)
                for (var i = 0; i < wordResults!.Length; i++)
                {
                    var word = wordResults[i];
                    var characters = word.Characters?.Select(character => new OcrCharacter(character.Text,
                        CharacterBoundsFor(character.BoxPoints))).ToArray();
                    if (characters is not null
                        && string.Concat(characters.Select(character => character.Text)) != word.Text)
                        characters = null;
                    words.Add(new OcrWord(word.Text, BoundsFor(word.BoxPoints), spaces[i], characters));
                }
            if (words.Count == 0) continue;
            var left = words.Min(word => word.Bounds.X);
            var top = words.Min(word => word.Bounds.Y);
            var right = words.Max(word => word.Bounds.X + word.Bounds.Width);
            var bottom = words.Max(word => word.Bounds.Y + word.Bounds.Height);
            lines.Add(new OcrLine(block.Text,
                new PixelBounds(left, top, right - left, bottom - top), words));
        }
        var rows = new List<List<OcrLine>>();
        foreach (var line in lines.OrderBy(line => line.Bounds.Y + line.Bounds.Height / 2))
        {
            var row = rows.FirstOrDefault(row => SameRow(row[0].Bounds, line.Bounds));
            if (row is null) rows.Add([line]);
            else row.Add(line);
        }
        var merged = rows.Select(row =>
        {
            var words = new List<OcrWord>();
            foreach (var (word, firstInBlock) in row.SelectMany(line =>
                         line.Words.Select((word, index) => (word, index == 0)))
                     .OrderBy(part => part.word.Bounds.X))
            {
                if (firstInBlock && words.Count > 0)
                {
                    var previous = words[^1];
                    var gap = word.Bounds.X - previous.Bounds.X - previous.Bounds.Width;
                    var threshold = Math.Max(2, Math.Min(previous.Bounds.Height, word.Bounds.Height) * 0.15);
                    var separateLatinWords = previous.Text.Length > 1 && word.Text.Length > 1
                        && previous.Text.All(c => c is >= 'A' and <= 'Z' or >= 'a' and <= 'z')
                        && word.Text.All(c => c is >= 'A' and <= 'Z' or >= 'a' and <= 'z');
                    words.Add(word with { SpaceBefore = separateLatinWords || gap >= threshold });
                }
                else words.Add(word);
            }
            var left = words.Min(word => word.Bounds.X);
            var top = words.Min(word => word.Bounds.Y);
            var right = words.Max(word => word.Bounds.X + word.Bounds.Width);
            var bottom = words.Max(word => word.Bounds.Y + word.Bounds.Height);
            return new OcrLine(OcrText.Join(words),
                new PixelBounds(left, top, right - left, bottom - top), words);
        }).OrderBy(line => line.Bounds.Y).ToArray();
        return new OcrDocument(string.Join(Environment.NewLine, merged.Select(line => line.Text)), merged);
    }

    private static PixelBounds BoundsFor(SKPointI[] points)
    {
        var left = points[0].X;
        var right = left;
        var top = points[0].Y;
        var bottom = top;
        for (var i = 1; i < points.Length; i++)
        {
            left = Math.Min(left, points[i].X);
            right = Math.Max(right, points[i].X);
            top = Math.Min(top, points[i].Y);
            bottom = Math.Max(bottom, points[i].Y);
        }
        return new PixelBounds(left, top, right - left, bottom - top);
    }

    private static PixelBounds CharacterBoundsFor(SKPointI[] points)
    {
        var bounds = BoundsFor(points);
        // Rounding very small OCR cells can collapse an edge to zero pixels.
        return bounds with { Width = Math.Max(1, bounds.Width), Height = Math.Max(1, bounds.Height) };
    }

    private static bool SameRow(PixelBounds first, PixelBounds second)
    {
        var overlap = Math.Max(0, Math.Min(first.Y + first.Height, second.Y + second.Height)
            - Math.Max(first.Y, second.Y));
        var centerDistance = Math.Abs(first.Y + first.Height / 2 - second.Y - second.Height / 2);
        return overlap >= Math.Min(first.Height, second.Height) * 0.45
            && centerDistance <= Math.Max(first.Height, second.Height) * 0.7;
    }

    private static RapidOcr GetEngine() => _engine ??= CreateEngine();

    private static RapidOcr CreateEngine()
    {
        var engine = new RapidOcr();
        var models = Path.Combine(AppContext.BaseDirectory, "models");
        var set = RapidOcrModelSet.PPOCRv6Small with
        {
            DetModelPath = Path.Combine(models, "v6", "PP-OCRv6_det_small.onnx"),
            RecModelPath = Path.Combine(models, "v6", "PP-OCRv6_rec_small.onnx"),
            KeysPath = Path.Combine(models, "v6", "ppocrv6_small_dict.txt")
        };
        try
        {
            var cores = Math.Clamp(Environment.ProcessorCount / 2, 1, 8);
            using var detOptions = RapidOcr.GetDefaultSessionOptions(cores);
            detOptions.GraphOptimizationLevel = GraphOptimizationLevel.ORT_ENABLE_ALL;
            detOptions.InterOpNumThreads = 1;
            // Avoid BFCArena power-of-two growth retaining gigabytes of scratch memory across varied capture sizes.
            detOptions.EnableCpuMemArena = false;
            detOptions.AddSessionConfigEntry("session.intra_op.allow_spinning", "0");
            detOptions.AddSessionConfigEntry("session.inter_op.allow_spinning", "0");

            // Recognizer runs concurrent LPT-scheduled crops across physical cores with 1 intra-op thread per call.
            using var recOptions = RapidOcr.GetDefaultSessionOptions(1);
            recOptions.GraphOptimizationLevel = GraphOptimizationLevel.ORT_ENABLE_ALL;
            recOptions.InterOpNumThreads = 1;
            recOptions.EnableCpuMemArena = false;
            recOptions.AddSessionConfigEntry("session.intra_op.allow_spinning", "0");
            recOptions.AddSessionConfigEntry("session.inter_op.allow_spinning", "0");

            engine.InitModels(set, new RapidOcrSessionOptions { Det = detOptions, Rec = recOptions });
            return engine;
        }
        catch
        {
            engine.Dispose();
            throw;
        }
    }
}
