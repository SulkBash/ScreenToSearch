using System.Drawing;

namespace screen_to_search;

internal sealed class NeuralOcrService
{
    private static readonly SemaphoreSlim Gate = new(1, 1);
    // Holds the out-of-process OcrWorkerClient (or InProcessOcrEngine fallback).
    // Kept as `_engine` for lifecycle self-test compatibility.
    private static IDisposable? _engine;
    private static readonly TimeSpan IdleTimeout = TimeSpan.FromSeconds(60);
    // One wake-up after the last request, rather than a recurring background poll.
    private static readonly System.Threading.Timer IdleTimer = new(
        _ => ReleaseIdleEngine(), null, Timeout.InfiniteTimeSpan, Timeout.InfiniteTimeSpan);

    internal static float LastDbNetMs { get; private set; }
    internal static float LastDetectMs { get; private set; }
    internal static int LastBlockCount { get; private set; }

    private static long _lastUse;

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
            ProcessMemory.TrimWorkingSet();
        }
        finally { Gate.Release(); }
    }

    public static void Shutdown()
    {
        IdleTimer.Change(Timeout.InfiniteTimeSpan, Timeout.InfiniteTimeSpan);
        if (!Gate.Wait(1000)) return;
        try
        {
            _engine?.Dispose();
            _engine = null;
        }
        finally { Gate.Release(); }
    }

    public async Task<OcrDocument> RecognizeAsync(byte[] image, CancellationToken cancellationToken = default,
        int maxSide = 0, bool includeCharacters = false, Point? focusPoint = null,
        Action<OcrDocument>? onPartial = null)
    {
        await Gate.WaitAsync(cancellationToken).ConfigureAwait(false);
        IdleTimer.Change(Timeout.InfiniteTimeSpan, Timeout.InfiniteTimeSpan);
        try
        {
            return await Task.Run(() =>
            {
                cancellationToken.ThrowIfCancellationRequested();
                return ExecuteWithEngine(
                    worker => worker.RecognizeEncoded(image, maxSide, includeCharacters, focusPoint, onPartial, cancellationToken),
                    inProc => inProc.RecognizeEncoded(image, maxSide, includeCharacters, focusPoint, onPartial, cancellationToken),
                    cancellationToken);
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
        CancellationToken cancellationToken = default, int maxSide = 0, bool includeCharacters = false,
        Point? focusPoint = null, Action<OcrDocument>? onPartial = null)
    {
        await Gate.WaitAsync(cancellationToken).ConfigureAwait(false);
        IdleTimer.Change(Timeout.InfiniteTimeSpan, Timeout.InfiniteTimeSpan);
        try
        {
            return await Task.Run(() =>
            {
                cancellationToken.ThrowIfCancellationRequested();
                return ExecuteWithEngine(
                    worker => worker.RecognizeRaw(bgraPixels, width, height, stride, maxSide, includeCharacters, focusPoint, onPartial, cancellationToken),
                    inProc => inProc.RecognizeRawBytes(bgraPixels, width, height, stride, maxSide, includeCharacters, focusPoint, onPartial, cancellationToken),
                    cancellationToken);
            }, cancellationToken).ConfigureAwait(false);
        }
        finally
        {
            _lastUse = Environment.TickCount64;
            IdleTimer.Change(IdleTimeout, Timeout.InfiniteTimeSpan);
            Gate.Release();
        }
    }

    private static OcrDocument ExecuteWithEngine(
        Func<OcrWorkerClient, (OcrDocument Document, float DbNetMs, float DetectMs, int BlockCount)> runWorker,
        Func<InProcessOcrEngine, (OcrDocument Document, float DbNetMs, float DetectMs, int BlockCount)> runInProcess,
        CancellationToken cancellationToken)
    {
        var engine = GetOrCreateEngine();
        if (engine is OcrWorkerClient worker)
        {
            try
            {
                var outcome = runWorker(worker);
                RecordTimings(outcome);
                return outcome.Document;
            }
            catch (OperationCanceledException)
            {
                throw;
            }
            catch (Exception) when (!cancellationToken.IsCancellationRequested)
            {
                // Worker exited or pipe broke unexpectedly: restart once cleanly.
                _engine?.Dispose();
                _engine = null;
                engine = GetOrCreateEngine();
                if (engine is OcrWorkerClient restarted)
                {
                    var outcome = runWorker(restarted);
                    RecordTimings(outcome);
                    return outcome.Document;
                }
            }
        }

        var fallbackOutcome = runInProcess((InProcessOcrEngine)engine);
        RecordTimings(fallbackOutcome);
        return fallbackOutcome.Document;
    }

    private static void RecordTimings((OcrDocument Document, float DbNetMs, float DetectMs, int BlockCount) outcome)
    {
        LastDbNetMs = outcome.DbNetMs;
        LastDetectMs = outcome.DetectMs;
        LastBlockCount = outcome.BlockCount;
    }

    private static IDisposable GetOrCreateEngine()
    {
        if (_engine is OcrWorkerClient existingWorker && existingWorker.IsAlive)
            return existingWorker;
        if (_engine is InProcessOcrEngine existingInProc)
            return existingInProc;

        _engine?.Dispose();
        _engine = null;

        if (Environment.GetEnvironmentVariable("SCREEN_TO_SEARCH_INPROC_OCR") != "1")
        {
            try
            {
                _engine = new OcrWorkerClient();
                return _engine;
            }
            catch
            {
                // Fall back to in-process if spawning a child worker is restricted.
            }
        }

        _engine = new InProcessOcrEngine();
        return _engine;
    }
}
