using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.IO.MemoryMappedFiles;
using System.IO.Pipes;
using System.Runtime.InteropServices;
using System.Text;
using Microsoft.ML.OnnxRuntime;
using RapidOcrNet;
using SkiaSharp;

namespace screen_to_search;

internal sealed class InProcessOcrEngine : IDisposable
{
    private readonly RapidOcr _engine;

    public InProcessOcrEngine()
    {
        var models = Path.Combine(AppContext.BaseDirectory, "models");
        var set = RapidOcrModelSet.PPOCRv6Small with
        {
            DetModelPath = Path.Combine(models, "v6", "PP-OCRv6_det_small.onnx"),
            RecModelPath = Path.Combine(models, "v6", "PP-OCRv6_rec_small.onnx"),
            KeysPath = Path.Combine(models, "v6", "ppocrv6_small_dict.txt")
        };

        var engine = new RapidOcr();
        try
        {
            var cores = Math.Clamp(Environment.ProcessorCount / 2, 1, 8);
            using var detOptions = RapidOcr.GetDefaultSessionOptions(cores);
            detOptions.GraphOptimizationLevel = GraphOptimizationLevel.ORT_ENABLE_ALL;
            detOptions.InterOpNumThreads = 1;
            detOptions.EnableCpuMemArena = false;
            detOptions.AddSessionConfigEntry("session.intra_op.allow_spinning", "0");
            detOptions.AddSessionConfigEntry("session.inter_op.allow_spinning", "0");

            using var recOptions = RapidOcr.GetDefaultSessionOptions(1);
            recOptions.GraphOptimizationLevel = GraphOptimizationLevel.ORT_ENABLE_ALL;
            recOptions.InterOpNumThreads = 1;
            recOptions.EnableCpuMemArena = false;
            recOptions.AddSessionConfigEntry("session.intra_op.allow_spinning", "0");
            recOptions.AddSessionConfigEntry("session.inter_op.allow_spinning", "0");

            engine.InitModels(set, new RapidOcrSessionOptions { Det = detOptions, Rec = recOptions });
            _engine = engine;
        }
        catch
        {
            engine.Dispose();
            throw;
        }
    }

    public (OcrDocument Document, float DbNetMs, float DetectMs, int BlockCount) RecognizeEncoded(
        byte[] image, int maxSide, bool includeCharacters, Point? focusPoint,
        Action<OcrDocument>? onPartial, CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        using var bitmap = SKBitmap.Decode(image)
            ?? throw new InvalidOperationException("The OCR image could not be decoded.");
        return RecognizeBitmap(bitmap, maxSide, includeCharacters, focusPoint, onPartial, cancellationToken);
    }

    public (OcrDocument Document, float DbNetMs, float DetectMs, int BlockCount) RecognizeRawPointer(
        IntPtr pixelPtr, int width, int height, int stride, int maxSide, bool includeCharacters,
        Point? focusPoint, Action<OcrDocument>? onPartial, CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        using var bitmap = new SKBitmap();
        var info = new SKImageInfo(width, height, SKColorType.Bgra8888, SKAlphaType.Opaque);
        if (!bitmap.InstallPixels(info, pixelPtr, stride))
            throw new InvalidOperationException("Could not wrap raw capture pixels for OCR.");
        return RecognizeBitmap(bitmap, maxSide, includeCharacters, focusPoint, onPartial, cancellationToken);
    }

    public (OcrDocument Document, float DbNetMs, float DetectMs, int BlockCount) RecognizeRawBytes(
        byte[] bgraPixels, int width, int height, int stride, int maxSide, bool includeCharacters,
        Point? focusPoint, Action<OcrDocument>? onPartial, CancellationToken cancellationToken)
    {
        var handle = GCHandle.Alloc(bgraPixels, GCHandleType.Pinned);
        try
        {
            return RecognizeRawPointer(handle.AddrOfPinnedObject(), width, height, stride,
                maxSide, includeCharacters, focusPoint, onPartial, cancellationToken);
        }
        finally { handle.Free(); }
    }

    private (OcrDocument Document, float DbNetMs, float DetectMs, int BlockCount) RecognizeBitmap(
        SKBitmap bitmap, int maxSide, bool includeCharacters, Point? focusPoint,
        Action<OcrDocument>? onPartial, CancellationToken cancellationToken)
    {
        var options = RapidOcrOptions.PPOCRv6 with
        {
            ReturnWordBox = true,
            ReturnWordCharacters = includeCharacters,
            RecMaxDegreeOfParallelism = Math.Clamp(Environment.ProcessorCount / 2, 1, 8)
        };
        if (maxSide > 0) options = options with { ImgResize = maxSide };

        OcrResult result;
        if (focusPoint is { } focus && onPartial is not null)
        {
            result = _engine.DetectProgressive(bitmap, options, new SKPointI(focus.X, focus.Y),
                blocks => onPartial(BuildDocument(blocks)), cancellationToken);
        }
        else
        {
            result = _engine.Detect(bitmap, options, null, cancellationToken);
        }

        return (BuildDocument(result.TextBlocks), result.DbNetTime, result.DetectTime, result.TextBlocks.Length);
    }

    private static OcrDocument BuildDocument(TextBlock[] blocks)
    {
        var lines = new List<OcrLine>(blocks.Length);
        foreach (var block in blocks)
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

    public void Dispose() => _engine.Dispose();
}

internal static class OcrWorkerHost
{
    public static int Run(string pipeName, int parentPid)
    {
        StartParentWatchdog(parentPid);
        using var cancelEvent = new EventWaitHandle(false, EventResetMode.ManualReset, pipeName + ".cancel");
        using var pipe = new NamedPipeClientStream(".", pipeName, PipeDirection.InOut, PipeOptions.None);
        try
        {
            pipe.Connect(10000);
        }
        catch
        {
            return 1;
        }

        using var reader = new BinaryReader(pipe, Encoding.UTF8, leaveOpen: true);
        using var writer = new BinaryWriter(pipe, Encoding.UTF8, leaveOpen: true);
        InProcessOcrEngine? engine = null;

        try
        {
            while (pipe.IsConnected)
            {
                byte op;
                try { op = reader.ReadByte(); }
                catch (EndOfStreamException) { break; }
                catch (IOException) { break; }

                if (op == OcrWorkerProtocol.ReqShutdown) break;

                var maxSide = reader.ReadInt32();
                var includeChars = reader.ReadBoolean();
                var hasFocus = reader.ReadBoolean();
                Point? focus = hasFocus ? new Point(reader.ReadInt32(), reader.ReadInt32()) : null;

                byte[]? encoded = null;
                string? mapName = null;
                int width = 0, height = 0, stride = 0;

                if (op == OcrWorkerProtocol.ReqRecognizeEncoded)
                {
                    var len = reader.ReadInt32();
                    encoded = reader.ReadBytes(len);
                }
                else if (op == OcrWorkerProtocol.ReqRecognizeRawShared)
                {
                    mapName = reader.ReadString();
                    width = reader.ReadInt32();
                    height = reader.ReadInt32();
                    stride = reader.ReadInt32();
                }
                else
                {
                    break;
                }

                using var cts = new CancellationTokenSource();
                using var doneEvent = new ManualResetEventSlim(false);
                var cancelWatcher = Task.Run(() =>
                {
                    var handles = new[] { cancelEvent, doneEvent.WaitHandle };
                    if (WaitHandle.WaitAny(handles) == 0)
                        cts.Cancel();
                });

                try
                {
                    if (cancelEvent.WaitOne(0)) cts.Cancel();
                    cts.Token.ThrowIfCancellationRequested();

                    engine ??= new InProcessOcrEngine();
                    var pipeWriteLock = new object();
                    void SendPartial(OcrDocument partial)
                    {
                        lock (pipeWriteLock)
                        {
                            writer.Write(OcrWorkerProtocol.ResPartialDocument);
                            OcrWorkerProtocol.WriteDocument(writer, partial);
                            writer.Flush();
                        }
                    }

                    (OcrDocument Doc, float DbNetMs, float DetectMs, int BlockCount) outcome;
                    if (op == OcrWorkerProtocol.ReqRecognizeEncoded)
                    {
                        outcome = engine.RecognizeEncoded(encoded!, maxSide, includeChars, focus,
                            hasFocus ? SendPartial : null, cts.Token);
                    }
                    else
                    {
                        using var mmf = MemoryMappedFile.OpenExisting(mapName!, MemoryMappedFileRights.Read);
                        using var accessor = mmf.CreateViewAccessor(0, (long)height * stride, MemoryMappedFileAccess.Read);
                        unsafe
                        {
                            byte* ptr = null;
                            accessor.SafeMemoryMappedViewHandle.AcquirePointer(ref ptr);
                            try
                            {
                                outcome = engine.RecognizeRawPointer((IntPtr)(ptr + accessor.PointerOffset),
                                    width, height, stride, maxSide, includeChars, focus,
                                    hasFocus ? SendPartial : null, cts.Token);
                            }
                            finally
                            {
                                accessor.SafeMemoryMappedViewHandle.ReleasePointer();
                            }
                        }
                    }

                    lock (pipeWriteLock)
                    {
                        writer.Write(OcrWorkerProtocol.ResFinalDocument);
                        writer.Write(outcome.DbNetMs);
                        writer.Write(outcome.DetectMs);
                        writer.Write(outcome.BlockCount);
                        OcrWorkerProtocol.WriteDocument(writer, outcome.Doc);
                        writer.Flush();
                    }
                }
                catch (OperationCanceledException)
                {
                    writer.Write(OcrWorkerProtocol.ResCanceled);
                    writer.Flush();
                }
                catch (Exception ex)
                {
                    writer.Write(OcrWorkerProtocol.ResError);
                    writer.Write(ex.Message);
                    writer.Flush();
                }
                finally
                {
                    doneEvent.Set();
                    cancelWatcher.Wait(200);
                }
            }
        }
        finally
        {
            engine?.Dispose();
        }
        return 0;
    }

    private static void StartParentWatchdog(int parentPid)
    {
        var thread = new Thread(() =>
        {
            try
            {
                using var parent = Process.GetProcessById(parentPid);
                parent.WaitForExit();
            }
            catch { }
            Environment.Exit(0);
        })
        {
            IsBackground = true,
            Name = "OcrWorkerParentWatchdog"
        };
        thread.Start();
    }
}
