using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.IO.MemoryMappedFiles;
using System.IO.Pipes;
using System.Reflection;
using System.Text;

namespace screen_to_search;

/// <summary>
/// Manages an out-of-process ScreenToSearch OCR worker connected over a named pipe + shared memory.
/// Keeping ONNX Runtime and SkiaSharp models in a short-lived worker ensures 100% OS-level memory
/// reclamation on idle exit and keeps the resident tray host lean.
/// </summary>
internal sealed class OcrWorkerClient : IDisposable
{
    private readonly string _pipeName;
    private readonly EventWaitHandle _cancelEvent;
    private readonly NamedPipeServerStream _pipe;
    private readonly BinaryWriter _writer;
    private readonly BinaryReader _reader;
    private readonly Process _process;
    private bool _disposed;

    public bool IsAlive => !_disposed && _pipe.IsConnected && !_process.HasExited;

    public OcrWorkerClient()
    {
        _pipeName = $"ScreenToSearch.OcrWorker.{Environment.ProcessId}.{Guid.NewGuid():N}";
        _cancelEvent = new EventWaitHandle(false, EventResetMode.ManualReset, _pipeName + ".cancel");
        _pipe = new NamedPipeServerStream(_pipeName, PipeDirection.InOut, 1,
            PipeTransmissionMode.Byte, PipeOptions.None);
        try
        {
            _process = StartWorkerProcess(_pipeName);
            using var connectCts = new CancellationTokenSource(TimeSpan.FromSeconds(10));
            _pipe.WaitForConnectionAsync(connectCts.Token).GetAwaiter().GetResult();
            _writer = new BinaryWriter(_pipe, Encoding.UTF8, leaveOpen: true);
            _reader = new BinaryReader(_pipe, Encoding.UTF8, leaveOpen: true);
        }
        catch
        {
            Dispose();
            throw;
        }
    }

    private static Process StartWorkerProcess(string pipeName)
    {
        var exe = Environment.ProcessPath
            ?? throw new InvalidOperationException("Cannot locate executable for OCR worker.");
        var psi = new ProcessStartInfo
        {
            FileName = exe,
            UseShellExecute = false,
            CreateNoWindow = true,
            WindowStyle = ProcessWindowStyle.Hidden
        };
        if (Path.GetFileNameWithoutExtension(exe).Equals("dotnet", StringComparison.OrdinalIgnoreCase))
        {
            var entryDll = Assembly.GetEntryAssembly()?.Location
                ?? throw new InvalidOperationException("Cannot locate entry assembly for OCR worker.");
            psi.ArgumentList.Add(entryDll);
        }
        psi.ArgumentList.Add("--ocr-worker");
        psi.ArgumentList.Add(pipeName);
        psi.ArgumentList.Add(Environment.ProcessId.ToString());
        return Process.Start(psi) ?? throw new InvalidOperationException("Could not start OCR worker process.");
    }

    public (OcrDocument Document, float DbNetMs, float DetectMs, int BlockCount) RecognizeEncoded(
        byte[] image, int maxSide, bool includeCharacters, Point? focusPoint,
        Action<OcrDocument>? onPartial, CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        _cancelEvent.Reset();
        using var reg = cancellationToken.Register(() => _cancelEvent.Set());

        _writer.Write(OcrWorkerProtocol.ReqRecognizeEncoded);
        _writer.Write(maxSide);
        _writer.Write(includeCharacters);
        _writer.Write(focusPoint.HasValue);
        if (focusPoint is { } fp)
        {
            _writer.Write(fp.X);
            _writer.Write(fp.Y);
        }
        _writer.Write(image.Length);
        _writer.Write(image);
        _writer.Flush();

        return ReadResponse(onPartial, cancellationToken);
    }

    public (OcrDocument Document, float DbNetMs, float DetectMs, int BlockCount) RecognizeRaw(
        byte[] bgraPixels, int width, int height, int stride, int maxSide, bool includeCharacters,
        Point? focusPoint, Action<OcrDocument>? onPartial, CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        _cancelEvent.Reset();
        using var reg = cancellationToken.Register(() => _cancelEvent.Set());

        var mapName = $"ScreenToSearch.Frame.{Environment.ProcessId}.{Guid.NewGuid():N}";
        using var mmf = MemoryMappedFile.CreateNew(mapName, (long)height * stride, MemoryMappedFileAccess.ReadWrite);
        using (var accessor = mmf.CreateViewAccessor(0, (long)height * stride, MemoryMappedFileAccess.Write))
        {
            accessor.WriteArray(0, bgraPixels, 0, height * stride);
        }

        _writer.Write(OcrWorkerProtocol.ReqRecognizeRawShared);
        _writer.Write(maxSide);
        _writer.Write(includeCharacters);
        _writer.Write(focusPoint.HasValue);
        if (focusPoint is { } fp)
        {
            _writer.Write(fp.X);
            _writer.Write(fp.Y);
        }
        _writer.Write(mapName);
        _writer.Write(width);
        _writer.Write(height);
        _writer.Write(stride);
        _writer.Flush();

        return ReadResponse(onPartial, cancellationToken);
    }

    private (OcrDocument Document, float DbNetMs, float DetectMs, int BlockCount) ReadResponse(
        Action<OcrDocument>? onPartial, CancellationToken cancellationToken)
    {
        while (true)
        {
            var tag = _reader.ReadByte();
            switch (tag)
            {
                case OcrWorkerProtocol.ResPartialDocument:
                    var partial = OcrWorkerProtocol.ReadDocument(_reader);
                    if (!cancellationToken.IsCancellationRequested)
                        onPartial?.Invoke(partial);
                    break;
                case OcrWorkerProtocol.ResFinalDocument:
                    var dbNetMs = _reader.ReadSingle();
                    var detectMs = _reader.ReadSingle();
                    var blockCount = _reader.ReadInt32();
                    var finalDoc = OcrWorkerProtocol.ReadDocument(_reader);
                    cancellationToken.ThrowIfCancellationRequested();
                    return (finalDoc, dbNetMs, detectMs, blockCount);
                case OcrWorkerProtocol.ResCanceled:
                    throw new OperationCanceledException(cancellationToken);
                case OcrWorkerProtocol.ResError:
                    throw new InvalidOperationException(_reader.ReadString());
                default:
                    throw new IOException($"Unexpected OCR worker response tag: {tag}.");
            }
        }
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        try { _cancelEvent.Set(); } catch { }
        try
        {
            if (_pipe.IsConnected && _writer is not null)
            {
                _writer.Write(OcrWorkerProtocol.ReqShutdown);
                _writer.Flush();
            }
        }
        catch { }
        try { _writer?.Dispose(); } catch { }
        try { _reader?.Dispose(); } catch { }
        try { _pipe.Dispose(); } catch { }
        try
        {
            if (_process is not null && !_process.HasExited)
            {
                if (!_process.WaitForExit(500))
                    _process.Kill(entireProcessTree: true);
            }
            _process?.Dispose();
        }
        catch { }
        try { _cancelEvent.Dispose(); } catch { }
    }
}
