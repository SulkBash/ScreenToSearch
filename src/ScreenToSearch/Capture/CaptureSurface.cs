using System.Buffers;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Drawing.Imaging;
using System.IO;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Windows.Forms;

namespace screen_to_search;

internal enum SelectionMode { Smart, Text, Rectangle, Lasso }

internal sealed class CaptureSurface : Form
{
    private sealed class SelectionState
    {
        public required SelectionMode Mode { get; set; }
        public required Rectangle Bounds { get; init; }
        public (byte[] Bgra, int Width, int Height, int Stride)? OcrRawCrop { get; set; }
        public Point[]? Polygon { get; init; }
        public int FirstWord { get; init; } = -1;
        public int LastWord { get; init; } = -1;
        public IReadOnlySet<int>? SelectedWords { get; init; }
        public OcrTextRange? CharacterRange { get; init; }
        public QrCodeTarget? QrCode { get; init; }
        public bool AutoClassify { get; init; }
        public string Text { get; set; } = "";
        public bool TextReady { get; set; }
    }

    private static readonly byte[] ShadeLut = CreateShadeLut();

    private readonly Bitmap _frame;
    private readonly Bitmap _shadedFrame;
    private readonly SolidBrush _selectedBrush = new(Color.FromArgb(100, 67, 132, 255));
    private readonly Pen _qrEdgePen = new(Color.FromArgb(20, 26, 41), 5);
    private readonly Pen _qrBorderPen = new(Color.FromArgb(104, 218, 255), 2);
    private readonly Pen _qrActivePen = new(Color.White, 2);
    private readonly Pen _outlineOuterPen = new(Color.FromArgb(45, 105, 244), 5);
    private readonly Pen _outlineInnerPen = new(Color.White, 2);
    private readonly Pen _lassoPen = new(Color.White, 3) { DashStyle = DashStyle.Dash };
    private readonly Font _buttonFont = new("Segoe UI", 9.5f);
    private byte[]? _frameRawBgra;
    private readonly int _frameWidth;
    private readonly int _frameHeight;
    private readonly int _frameStride;
    private byte[]? _framePng;
    private readonly AppSettings _settings;
    private readonly NeuralOcrService _cropOcr = new();
    private readonly ScreenOcrPipeline _screenOcr = new();
    private readonly CancellationTokenSource _captureCancellation = new();
    private readonly FlowLayoutPanel _toolbar;
    private readonly FlowLayoutPanel _actions;
    private readonly Panel _qrActions;
    private readonly TextBox _qrPreview;
    private readonly Button _openQrLink;
    private readonly Button _copyQrContents;
    private readonly Stack<SelectionState?> _history = new();
    private readonly List<Point> _drawing = new();
    private IReadOnlyList<OcrHit> _hits = [];
    private IReadOnlyList<OcrLine> _lines = [];
    private IReadOnlyList<TextGroup> _groups = [];
    private int[] _wordGroups = [];
    private OcrHitIndex _hitIndex = new([]);
    private QrCodeTarget[] _qrTargets = [];
    private QrCodeTarget? _hoverQr;
    private SelectionState? _selection;
    private SelectionMode _mode = SelectionMode.Smart;
    private Point? _start;
    private int _dragWordStart = -1;
    private TextGroup? _dragGroup;
    private int _focusedWord = -1;
    private int _focusedCharacter;
    private OcrTextPosition? _keyboardAnchor;
    private int _hoverWord = -1;
    private OcrTextPosition? _hoverCharacter;
    private int _hoverLine = -1;
    private int _selectionVersion;
    private bool _dragging;
    private bool _resourcesDisposed;

    public CaptureSurface(MonitorFrame captured, AppSettings settings)
    {
        _settings = settings;
        _frameWidth = captured.Width;
        _frameHeight = captured.Height;
        _frameStride = captured.Stride;
        if (captured.RawBgra is { } raw)
        {
            _frameRawBgra = raw;
            _frame = MonitorFrame.CreateBitmapFromRaw(raw, captured.Width, captured.Height, captured.Stride);
            _shadedFrame = CreateShadedBitmapFromRaw(raw, captured.Width, captured.Height, captured.Stride);
        }
        else
        {
            _framePng = captured.Png;
            using var stream = new MemoryStream(captured.Png);
            using var decoded = new Bitmap(stream);
            _frame = CopyToOpaque32bpp(decoded);
            _shadedFrame = CreateShadedBitmap(_frame);
        }

        FormBorderStyle = FormBorderStyle.None;
        AutoScaleMode = AutoScaleMode.None;
        Text = "Screen to Search surface";
        StartPosition = FormStartPosition.Manual;
        Bounds = captured.Monitor.PixelBounds;
        ShowInTaskbar = false;
        TopMost = true;
        KeyPreview = true;
        DoubleBuffered = true;
        Cursor = Cursors.Cross;

        _toolbar = new FlowLayoutPanel
        {
            BackColor = Color.FromArgb(28, 34, 50),
            Padding = new Padding(5),
            WrapContents = false,
            AutoScroll = true,
            Location = new Point(14, 14),
            Size = new Size(Math.Min(314, Math.Max(200, ClientSize.Width - 28)), 48),
            TabStop = false
        };
        AddToolbarButton("Smart (A)", () => SetMode(SelectionMode.Smart));
        AddToolbarButton("Text (T)", () => SetMode(SelectionMode.Text));
        AddToolbarButton("Close", Close);
        Controls.Add(_toolbar);
        AccessibleDescription = "Reading screen text… You can drag an area while it scans.";

        _actions = new FlowLayoutPanel
        {
            BackColor = Color.FromArgb(28, 34, 50),
            Padding = new Padding(6),
            WrapContents = true,
            AutoScroll = true,
            Size = new Size(Math.Min(690, Math.Max(240, ClientSize.Width - 20)),
                ClientSize.Width < 700 ? 92 : 52),
            Visible = false,
            TabStop = false
        };
        AddActionButton("Search text", SelectionActionKind.SearchText);
        AddActionButton("Translate", SelectionActionKind.Translate);
        AddActionButton("Copy text", SelectionActionKind.CopyText);
        AddActionButton("Copy image", SelectionActionKind.CopyImage);
        Controls.Add(_actions);

        _qrActions = new Panel
        {
            BackColor = _actions.BackColor,
            Size = new Size(Math.Min(458, Math.Max(272, ClientSize.Width - 20)), 105),
            Visible = false,
            TabStop = false
        };
        _qrPreview = new TextBox
        {
            AccessibleName = "QR code contents",
            ReadOnly = true,
            Multiline = true,
            ScrollBars = ScrollBars.Vertical,
            BackColor = Color.FromArgb(20, 26, 41),
            ForeColor = Color.White,
            Font = Font,
            Location = new Point(8, 8),
            Size = new Size(_qrActions.Width - 16, 47),
            Anchor = AnchorStyles.Top | AnchorStyles.Left | AnchorStyles.Right
        };
        var qrButtons = new FlowLayoutPanel
        {
            Dock = DockStyle.Bottom,
            Height = 44,
            Padding = new Padding(6, 0, 0, 0),
            WrapContents = false
        };
        _openQrLink = MakeButton("Open link", 122);
        _openQrLink.Click += (_, _) => ExecuteAction(SelectionActionKind.OpenLink);
        _copyQrContents = MakeButton("Copy contents", 122);
        _copyQrContents.Click += (_, _) => ExecuteAction(SelectionActionKind.CopyQrContents);
        qrButtons.Controls.Add(_openQrLink);
        qrButtons.Controls.Add(_copyQrContents);
        _qrActions.Controls.Add(_qrPreview);
        _qrActions.Controls.Add(qrButtons);
        Controls.Add(_qrActions);
    }

    private void AddToolbarButton(string label, Action action)
    {
        var button = MakeButton(label, 94);
        button.Click += (_, _) => action();
        _toolbar.Controls.Add(button);
    }

    private void AddActionButton(string label, SelectionActionKind kind)
    {
        var button = MakeButton(label, 122);
        button.Click += (_, _) => ExecuteAction(kind);
        _actions.Controls.Add(button);
    }

    private Button MakeButton(string label, int width) => new()
    {
        Text = label,
        AccessibleName = label,
        Width = width,
        Height = 34,
        Margin = new Padding(2),
        FlatStyle = FlatStyle.Flat,
        BackColor = Color.FromArgb(51, 70, 111),
        ForeColor = Color.White,
        Font = _buttonFont,
        Cursor = Cursors.Hand,
        TabStop = true
    };

    private static byte[] CreateShadeLut()
    {
        // Alpha 105/255 black overlay over opaque pixels: out = in * (255 - 105) / 255.
        var lut = new byte[256];
        for (var i = 0; i < 256; i++)
            lut[i] = (byte)((i * 150 + 127) / 255);
        return lut;
    }

    private static Bitmap CopyToOpaque32bpp(Bitmap source)
    {
        var copy = new Bitmap(source.Width, source.Height, PixelFormat.Format32bppRgb);
        using var g = Graphics.FromImage(copy);
        g.CompositingMode = CompositingMode.SourceCopy;
        g.DrawImage(source, new Rectangle(0, 0, source.Width, source.Height),
            new Rectangle(0, 0, source.Width, source.Height), GraphicsUnit.Pixel);
        return copy;
    }

    private static Bitmap CreateShadedBitmapFromRaw(byte[] rawBgra, int width, int height, int stride)
    {
        var shaded = new Bitmap(width, height, PixelFormat.Format32bppRgb);
        var data = shaded.LockBits(new Rectangle(0, 0, width, height), ImageLockMode.WriteOnly, PixelFormat.Format32bppRgb);
        var rowBuf = ArrayPool<byte>.Shared.Rent(stride);
        try
        {
            var lut = ShadeLut;
            ref byte lutRef = ref lut[0];
            ref byte srcBase = ref MemoryMarshal.GetArrayDataReference(rawBgra);
            ref byte dstBase = ref MemoryMarshal.GetArrayDataReference(rowBuf);
            for (var y = 0; y < height; y++)
            {
                ref byte rowSrc = ref Unsafe.Add(ref srcBase, y * stride);
                for (var i = 0; i < stride; i += 4)
                {
                    Unsafe.Add(ref dstBase, i) = Unsafe.Add(ref lutRef, Unsafe.Add(ref rowSrc, i));
                    Unsafe.Add(ref dstBase, i + 1) = Unsafe.Add(ref lutRef, Unsafe.Add(ref rowSrc, i + 1));
                    Unsafe.Add(ref dstBase, i + 2) = Unsafe.Add(ref lutRef, Unsafe.Add(ref rowSrc, i + 2));
                    Unsafe.Add(ref dstBase, i + 3) = 255;
                }
                Marshal.Copy(rowBuf, 0, data.Scan0 + y * data.Stride, stride);
            }
        }
        finally
        {
            ArrayPool<byte>.Shared.Return(rowBuf);
            shaded.UnlockBits(data);
        }
        return shaded;
    }

    private static Bitmap CreateShadedBitmap(Bitmap source)
    {
        var width = source.Width;
        var height = source.Height;
        var stride = width * 4;
        var raw = ArrayPool<byte>.Shared.Rent(height * stride);
        try
        {
            var data = source.LockBits(new Rectangle(0, 0, width, height), ImageLockMode.ReadOnly, PixelFormat.Format32bppRgb);
            try
            {
                if (data.Stride == stride)
                    Marshal.Copy(data.Scan0, raw, 0, height * stride);
                else
                    for (var y = 0; y < height; y++)
                        Marshal.Copy(data.Scan0 + y * data.Stride, raw, y * stride, stride);
            }
            finally { source.UnlockBits(data); }
            return CreateShadedBitmapFromRaw(raw, width, height, stride);
        }
        finally { ArrayPool<byte>.Shared.Return(raw); }
    }

    protected override void OnShown(EventArgs e)
    {
        base.OnShown(e);
        Activate();
        var cursorLocal = PointToClient(Cursor.Position);
        Point? focus = ClientRectangle.Contains(cursorLocal) ? cursorLocal : null;
        if (_frameRawBgra is { } raw)
        {
            _frameRawBgra = null;
            _ = ScanQrCodesRawAsync(raw, _frameWidth, _frameHeight, _frameStride);
            _ = RecognizeFrameRawAsync(raw, _frameWidth, _frameHeight, _frameStride, focus);
            return;
        }
        var image = _framePng;
        _framePng = null;
        if (image is null) return;
        _ = ScanQrCodesAsync(image);
        _ = RecognizeFrameAsync(image, focus);
    }

    private async Task ScanQrCodesRawAsync(byte[] rawBgra, int width, int height, int stride)
    {
        try
        {
            var token = _captureCancellation.Token;
            var targets = await Task.Run(() => ScreenQrScanner.FindCodes(rawBgra, width, height, stride, token), token);
            ApplyQrTargets(targets);
        }
        catch (OperationCanceledException) { }
        catch (Exception ex)
        {
            System.Diagnostics.Trace.TraceWarning($"QR recognition unavailable: {ex.Message}");
        }
    }

    private async Task ScanQrCodesAsync(byte[] image)
    {
        try
        {
            var token = _captureCancellation.Token;
            var targets = await Task.Run(() => ScreenQrScanner.FindCodes(image, token), token);
            ApplyQrTargets(targets);
        }
        catch (OperationCanceledException) { }
        catch (Exception ex)
        {
            System.Diagnostics.Trace.TraceWarning($"QR recognition unavailable: {ex.Message}");
        }
    }

    private void ApplyQrTargets(QrCodeTarget[] targets) => RunOnUi(() =>
    {
        _qrTargets = targets;
        if (_mode == SelectionMode.Smart && targets.Length > 0)
        {
            PositionToolbar();
            if (_selection is null) SetStatus("Click a highlighted QR code or press Q.");
            Invalidate();
        }
    });

    private async Task RecognizeFrameRawAsync(byte[] rawBgra, int width, int height, int stride, Point? focus)
    {
        try
        {
            var detailed = await _screenOcr.RecognizeRawAsync(rawBgra, width, height, stride,
                _captureCancellation.Token, focus, ApplyPartialFrameOcr);
            ApplyFrameOcr(detailed);
        }
        catch (OperationCanceledException) { }
        catch (Exception ex)
        {
            RunOnUi(() => SetStatus($"OCR unavailable: {ex.Message}"));
        }
    }

    private async Task RecognizeFrameAsync(byte[] image, Point? focus)
    {
        try
        {
            var detailed = await _screenOcr.RecognizeAsync(image, _captureCancellation.Token, focus, ApplyPartialFrameOcr);
            ApplyFrameOcr(detailed);
        }
        catch (OperationCanceledException) { }
        catch (Exception ex)
        {
            RunOnUi(() => SetStatus($"OCR unavailable: {ex.Message}"));
        }
    }

    private void ApplyPartialFrameOcr(OcrDocument partial) => RunOnUi(() =>
    {
        if (_selection is not null || _dragging || partial.Lines.Count == 0) return;
        _lines = partial.Lines;
        RebuildTextTargets();
        SetStatus($"{_hits.Count} nearby words ready… reading remaining text.");
        Invalidate();
    });

    private void ApplyFrameOcr(OcrDocument detailed) => RunOnUi(() =>
    {
        if (_selection is null && !_dragging)
        {
            _lines = detailed.Lines;
            _focusedWord = _hoverWord = _hoverLine = -1;
            _focusedCharacter = 0;
            _keyboardAnchor = null;
            _hoverCharacter = null;
        }
        else
        {
            var merged = new OcrDocumentBuilder(new OcrDocument("", _lines));
            merged.Add(detailed, new Rectangle(Point.Empty, _frame.Size));
            _lines = merged.Build().Lines;
        }
        RebuildTextTargets();
        if (_selection is null)
            SetStatus(_mode == SelectionMode.Smart && _qrTargets.Length > 0
                ? "Click a highlighted QR code or press Q."
                : _hits.Count == 0
                    ? "No words found. Drag an area to select its image."
                    : $"{_hits.Count} words ready. Tap/sweep text, or drag a text-free area for its image.");
        Invalidate();
    });

    private void SetMode(SelectionMode mode)
    {
        _mode = mode;
        _keyboardAnchor = null;
        _hoverWord = _hoverLine = -1;
        _hoverCharacter = null;
        _hoverQr = null;
        Cursor = Cursors.Cross;
        PositionToolbar();
        SetStatus(mode switch
        {
            SelectionMode.Smart when _qrTargets.Length > 0 => "Click a highlighted QR code or press Q.",
            SelectionMode.Smart => "Smart mode: tap/sweep words or drag a text-free area to select its image.",
            SelectionMode.Text => "Text mode: tap a character or drag across recognized text.",
            SelectionMode.Rectangle => "Rectangle mode: drag around text or an image.",
            _ => "Lasso mode: draw around an image or text."
        });
        Invalidate();
    }

    protected override void OnPaint(PaintEventArgs e)
    {
        base.OnPaint(e);
        var g = e.Graphics;
        var clip = Rectangle.Intersect(e.ClipRectangle, ClientRectangle);
        if (clip.IsEmpty) clip = ClientRectangle;

        // Blit only the dirty region from the pre-shaded opaque 32bpp bitmap (zero per-frame alpha fill).
        g.CompositingMode = CompositingMode.SourceCopy;
        g.InterpolationMode = InterpolationMode.NearestNeighbor;
        g.PixelOffsetMode = PixelOffsetMode.None;
        g.DrawImage(_shadedFrame, clip, clip, GraphicsUnit.Pixel);

        if (_selection is not null && (_selection.QrCode is null || _mode != SelectionMode.Smart))
        {
            var selBounds = Rectangle.Intersect(_selection.Bounds, clip);
            if (!selBounds.IsEmpty)
            {
                if (_selection.Polygon is { Length: >= 3 } polygon)
                {
                    var state = g.Save();
                    using var path = new GraphicsPath();
                    path.AddPolygon(polygon);
                    g.SetClip(path, CombineMode.Intersect);
                    g.DrawImage(_frame, selBounds, selBounds, GraphicsUnit.Pixel);
                    g.Restore(state);
                }
                else
                {
                    g.DrawImage(_frame, selBounds, selBounds, GraphicsUnit.Pixel);
                }
            }
        }

        g.CompositingMode = CompositingMode.SourceOver;
        g.SmoothingMode = SmoothingMode.AntiAlias;

        if (_selection is not null && (_selection.QrCode is null || _mode != SelectionMode.Smart))
            DrawOutline(g, _selection.Bounds, _selection.Polygon);

        if (_mode is SelectionMode.Smart or SelectionMode.Text)
        {
            IReadOnlySet<int>? selectedWords = null;
            (int First, int Last)? selectedRangeBounds = null;
            OcrTextRange? characterRange = null;
            if (_dragging && _dragGroup is not null && _start is not null && _drawing.Count > 0)
            {
                var end = _drawing[^1];
                if (IsTap(_start.Value, end))
                {
                    if (_mode == SelectionMode.Text && _dragWordStart >= 0)
                    {
                        var position = OcrSelection.PositionAt(_hits, _dragWordStart, _start.Value);
                        characterRange = OcrTextRange.Between(position, position);
                    }
                    else
                    {
                        var range = OcrSelection.TapRange(_hits, _dragGroup, _dragWordStart,
                            _mode == SelectionMode.Text);
                        if (range is { } target) selectedRangeBounds = (target.First, target.Last);
                        else selectedWords = _dragGroup.WordIndices.ToHashSet();
                    }
                }
                else
                {
                    var endWord = FindWordAt(end, extendHorizontally: true);
                    if (endWord >= 0)
                    {
                        if (_mode == SelectionMode.Smart)
                        {
                            var first = Math.Min(_dragWordStart, endWord);
                            var last = Math.Max(_dragWordStart, endWord);
                            selectedRangeBounds = (first, last);
                        }
                        else
                            characterRange = OcrTextRange.Between(
                                OcrSelection.PositionAt(_hits, _dragWordStart, _start.Value),
                                OcrSelection.PositionAt(_hits, endWord, end));
                    }
                }
            }
            else if (!_dragging && _selection?.Mode == SelectionMode.Text)
            {
                selectedWords = _selection.SelectedWords;
                characterRange = _selection.CharacterRange;
            }

            if (characterRange is { } selectedRange)
            {
                for (var i = selectedRange.First.WordIndex; i <= selectedRange.Last.WordIndex; i++)
                {
                    var word = _hits[i].Word;
                    var (first, last) = OcrSelection.CharacterIndices(selectedRange, i, word);
                    DrawHighlightIfVisible(g, OcrSelection.SelectedBounds(word, first, last), clip);
                }
            }
            else if (selectedRangeBounds is { } spanRange)
            {
                var lo = Math.Max(0, spanRange.First);
                var hi = Math.Min(_hits.Count - 1, spanRange.Last);
                for (var index = lo; index <= hi; index++)
                    DrawHighlightIfVisible(g, _hits[index].Word.Bounds, clip);
            }
            else if (selectedWords is not null)
                foreach (var index in selectedWords)
                    if (index >= 0 && index < _hits.Count)
                        DrawHighlightIfVisible(g, _hits[index].Word.Bounds, clip);

            DrawFocus(g, _hoverWord, selectedWords, selectedRangeBounds, characterRange, clip);
            if (_focusedWord != _hoverWord)
                DrawFocus(g, _focusedWord, selectedWords, selectedRangeBounds, characterRange, clip);
        }

        if (_mode == SelectionMode.Smart && _qrTargets.Length > 0)
        {
            foreach (var code in _qrTargets)
            {
                var bounds = code.Bounds;
                var inflated = Rectangle.Inflate(bounds, 4, 4);
                if (!inflated.IntersectsWith(clip)) continue;
                g.CompositingMode = CompositingMode.SourceCopy;
                g.DrawImage(_frame, bounds, bounds, GraphicsUnit.Pixel);
                g.CompositingMode = CompositingMode.SourceOver;
                g.DrawRectangle(_qrEdgePen, bounds);
                g.DrawRectangle(ReferenceEquals(code, _hoverQr) || ReferenceEquals(code, _selection?.QrCode)
                    ? _qrActivePen : _qrBorderPen, bounds);
            }
        }

        if (_dragging && _start is not null && _drawing.Count > 0
            && !IsTap(_start.Value, _drawing[^1]))
        {
            var areaDrag = _mode == SelectionMode.Rectangle
                || _mode == SelectionMode.Smart && _dragGroup is null
                || (_mode is SelectionMode.Smart or SelectionMode.Text) && _dragGroup is not null
                    && FindWordAt(_drawing[^1], extendHorizontally: true) < 0;
            if (areaDrag)
                DrawOutline(g, SelectionImage.RectangleBetween(_start.Value, _drawing[^1], _frame.Size), null);
        }
        if (_dragging && _mode == SelectionMode.Lasso && _drawing.Count > 1)
        {
            g.DrawLines(_lassoPen, CollectionsMarshal.AsSpan(_drawing).ToArray());
        }
    }

    private void DrawHighlightIfVisible(Graphics graphics, PixelBounds bounds, Rectangle clip)
    {
        var box = BoundsRectangle(bounds);
        if (!Rectangle.Inflate(box, 2, 2).IntersectsWith(clip)) return;
        graphics.FillRectangle(_selectedBrush, box);
        graphics.DrawRectangle(Pens.White, box);
    }

    private void DrawFocus(Graphics graphics, int index, IReadOnlySet<int>? selectedWords,
        (int First, int Last)? selectedRangeBounds, OcrTextRange? characterRange, Rectangle clip)
    {
        if (index < 0 || index >= _hits.Count
            || selectedWords?.Contains(index) == true
            || selectedRangeBounds is { } sr && index >= sr.First && index <= sr.Last)
            return;
        var word = _hits[index].Word;
        var character = index == _hoverWord && _hoverCharacter is { } position
            ? position.CharacterIndex : index == _focusedWord ? _focusedCharacter : -1;
        if (characterRange is { } range && index >= range.First.WordIndex && index <= range.Last.WordIndex)
        {
            var (first, last) = OcrSelection.CharacterIndices(range, index, word);
            if (_mode != SelectionMode.Text || character < 0 || character >= first && character <= last)
                return;
        }
        var bounds = _mode == SelectionMode.Text && character >= 0
            ? OcrSelection.SelectedBounds(word, character, character) : word.Bounds;
        var box = BoundsRectangle(bounds);
        if (!Rectangle.Inflate(box, 2, 2).IntersectsWith(clip)) return;
        graphics.DrawRectangle(Pens.White, box);
    }

    private void DrawOutline(Graphics graphics, Rectangle bounds, Point[]? polygon)
    {
        if (polygon is { Length: >= 3 })
        {
            graphics.DrawPolygon(_outlineOuterPen, polygon);
            graphics.DrawPolygon(_outlineInnerPen, polygon);
        }
        else if (bounds.Width > 0 && bounds.Height > 0)
        {
            graphics.DrawRectangle(_outlineOuterPen, bounds);
            graphics.DrawRectangle(_outlineInnerPen, bounds);
        }
    }

    protected override void OnMouseDown(MouseEventArgs e)
    {
        base.OnMouseDown(e);
        if (e.Button != MouseButtons.Left) return;
        Focus();
        _keyboardAnchor = null;
        if (_mode is SelectionMode.Smart or SelectionMode.Text)
        {
            _dragWordStart = FindWordAt(e.Location);
            var groupIndex = FindGroupAt(e.Location, _dragWordStart);
            _dragGroup = groupIndex >= 0 ? _groups[groupIndex] : null;
            if (_dragGroup is null)
            {
                _dragWordStart = -1;
            }
            else
            {
                if (_dragWordStart < 0)
                    _dragWordStart = _dragGroup.WordIndices.MinBy(index =>
                        DistanceSquared(e.Location, CenterOf(WordRectangle(_hits[index].Word))));
                _focusedWord = _dragWordStart;
                _focusedCharacter = OcrSelection.PositionAt(_hits, _dragWordStart, e.Location).CharacterIndex;
            }
        }
        _start = Clamp(e.Location);
        _drawing.Clear();
        _drawing.Add(_start.Value);
        _dragging = true;
        Capture = true;
        Invalidate();
    }

    protected override void OnMouseMove(MouseEventArgs e)
    {
        base.OnMouseMove(e);
        if (!_dragging)
        {
            var qr = FindQrAt(e.Location);
            var textMode = qr is null && (_mode is SelectionMode.Smart or SelectionMode.Text);
            var hover = textMode ? FindWordAt(e.Location) : -1;
            var line = textMode ? FindGroupAt(e.Location, hover) : -1;
            OcrTextPosition? character = _mode == SelectionMode.Text && hover >= 0
                ? OcrSelection.PositionAt(_hits, hover, e.Location) : null;
            if (hover != _hoverWord || line != _hoverLine || !ReferenceEquals(qr, _hoverQr))
            {
                var oldWord = _hoverWord;
                var oldQr = _hoverQr;
                _hoverQr = qr;
                _hoverWord = hover;
                _hoverLine = line;
                _hoverCharacter = character;
                Cursor = qr is not null || hover >= 0 || line >= 0 ? Cursors.Hand : Cursors.Cross;
                InvalidateHoverTarget(oldWord, oldQr);
                InvalidateHoverTarget(hover, qr);
            }
            else if (character != _hoverCharacter)
            {
                var oldBounds = HoverCharacterBounds(_hoverCharacter);
                var newBounds = HoverCharacterBounds(character);
                _hoverCharacter = character;
                if (!oldBounds.IsEmpty) Invalidate(oldBounds);
                if (!newBounds.IsEmpty) Invalidate(newBounds);
            }
            return;
        }
        var point = Clamp(e.Location);
        if (_drawing.Count > 0 && DistanceSquared(_drawing[^1], point) <= 9) return;
        var prevEnd = _drawing.Count > 0 ? _drawing[^1] : point;
        if (_mode == SelectionMode.Lasso || _drawing.Count < 2) _drawing.Add(point);
        else _drawing[^1] = point;
        if (_mode == SelectionMode.Rectangle || (_mode == SelectionMode.Smart && _dragGroup is null))
        {
            var oldRect = Rectangle.Inflate(SelectionImage.RectangleBetween(_start!.Value, prevEnd, _frame.Size), 6, 6);
            var newRect = Rectangle.Inflate(SelectionImage.RectangleBetween(_start.Value, point, _frame.Size), 6, 6);
            Invalidate(Rectangle.Union(oldRect, newRect));
        }
        else if (_mode == SelectionMode.Lasso && _drawing.Count >= 2)
        {
            var seg = Rectangle.Inflate(SelectionImage.RectangleBetween(prevEnd, point, _frame.Size), 6, 6);
            Invalidate(seg);
        }
        else
        {
            Invalidate();
        }
    }

    private void InvalidateHoverTarget(int wordIndex, QrCodeTarget? qr)
    {
        if (qr is not null)
        {
            var r = qr.Bounds;
            r.Inflate(6, 6);
            Invalidate(r);
        }
        if (wordIndex >= 0 && wordIndex < _hits.Count)
        {
            var r = BoundsRectangle(_hits[wordIndex].Word.Bounds);
            r.Inflate(4, 4);
            Invalidate(r);
        }
    }

    protected override void OnMouseLeave(EventArgs e)
    {
        base.OnMouseLeave(e);
        if (_dragging || _hoverQr is null && _hoverWord < 0 && _hoverLine < 0) return;
        var oldWord = _hoverWord;
        var oldQr = _hoverQr;
        _hoverQr = null;
        _hoverWord = _hoverLine = -1;
        _hoverCharacter = null;
        Cursor = Cursors.Cross;
        InvalidateHoverTarget(oldWord, oldQr);
    }

    protected override void OnMouseUp(MouseEventArgs e)
    {
        base.OnMouseUp(e);
        if (!_dragging || e.Button != MouseButtons.Left) return;
        Capture = false;
        _dragging = false;
        var end = Clamp(e.Location);
        try
        {
            if (_start is { } start && IsTap(start, end) && FindQrAt(start) is { } qrCode)
                SelectQrCode(qrCode);
            else if (_mode is SelectionMode.Smart or SelectionMode.Text && _dragGroup is not null && _start is not null)
            {
                var endWord = FindWordAt(end, extendHorizontally: true);
                if (IsTap(_start.Value, end))
                    SelectAtPoint(_dragGroup, _dragWordStart, _start.Value);
                else if (endWord >= 0)
                {
                    if (_mode == SelectionMode.Smart)
                    {
                        _focusedWord = endWord;
                        _focusedCharacter = OcrSelection.PositionAt(_hits, endWord, end).CharacterIndex;
                        SelectWords(_dragWordStart, endWord);
                    }
                    else
                    {
                        var first = OcrSelection.PositionAt(_hits, _dragWordStart, _start.Value);
                        var last = OcrSelection.PositionAt(_hits, endWord, end);
                        _focusedWord = last.WordIndex;
                        _focusedCharacter = last.CharacterIndex;
                        _keyboardAnchor = first;
                        SelectCharacters(OcrTextRange.Between(first, last));
                    }
                }
                else
                {
                    var bounds = SelectionImage.RectangleBetween(_start.Value, end, _frame.Size);
                    var words = OcrSelection.WordsInside(_hits, bounds);
                    if (words.Count > 0) SelectSpatialWords(bounds, words);
                    else if (_mode == SelectionMode.Smart) SelectShape(bounds, null, autoClassify: true);
                    else SetStatus("No words found in that area.");
                }
            }
            else if (_mode == SelectionMode.Text && _start is not null)
            {
                if (IsTap(_start.Value, end))
                    _ = RecognizeAtPointAsync(end, _selectionVersion);
                else SetStatus("No text found at the drag start. Try Smart or Rectangle.");
            }
            else if (_mode == SelectionMode.Smart && _start is not null)
            {
                var bounds = SelectionImage.RectangleBetween(_start.Value, end, _frame.Size);
                if (bounds.Width >= 8 && bounds.Height >= 8)
                {
                    var words = OcrSelection.WordsInside(_hits, bounds);
                    if (words.Count > 0) SelectSpatialWords(bounds, words);
                    else SelectShape(bounds, null, autoClassify: true);
                }
                else _ = RecognizeAtPointAsync(end, _selectionVersion);
            }
            else if (_mode == SelectionMode.Rectangle && _start is not null)
                SelectShape(SelectionImage.RectangleBetween(_start.Value, end, _frame.Size), null);
            else if (_mode == SelectionMode.Lasso)
            {
                _drawing.Add(end);
                SelectShape(SelectionImage.LassoBounds(_drawing, _frame.Size), _drawing.ToArray());
            }
        }
        catch (Exception ex) { SetStatus($"Selection failed: {ex.Message}"); }
        _start = null;
        _drawing.Clear();
        _dragWordStart = -1;
        _dragGroup = null;
        Invalidate();
    }

    private QrCodeTarget? FindQrAt(Point point) => _mode == SelectionMode.Smart
        ? Array.Find(_qrTargets, target => target.Bounds.Contains(point)) : null;

    private void SelectQrCode(QrCodeTarget code)
    {
        if (ReferenceEquals(code, _selection?.QrCode)) return;
        Commit(new SelectionState
        {
            Mode = SelectionMode.Smart,
            Bounds = code.Bounds,
            QrCode = code,
            Text = code.Text,
            TextReady = true
        });
        SetStatus("QR code selected. Review its contents or choose an action.");
    }

    private void SelectGroup(TextGroup group)
    {
        var bounds = SelectionImage.WordBounds(group.WordIndices.Select(i => _hits[i].Word), _frame.Size);
        if (bounds.IsEmpty) return;
        Commit(new SelectionState
        {
            Mode = SelectionMode.Text,
            Bounds = bounds,
            FirstWord = group.WordIndices[0],
            LastWord = group.WordIndices[^1],
            SelectedWords = group.WordIndices.ToHashSet(),
            Text = group.Text,
            TextReady = true
        });
        SetStatus("Text selected. Choose an action or draw a new selection.");
    }

    private void SelectAtPoint(TextGroup group, int wordIndex, Point point)
    {
        if (_mode == SelectionMode.Text && wordIndex >= 0)
        {
            var position = OcrSelection.PositionAt(_hits, wordIndex, point);
            _focusedWord = position.WordIndex;
            _focusedCharacter = position.CharacterIndex;
            _keyboardAnchor = position;
            SelectCharacters(OcrTextRange.Between(position, position));
            return;
        }
        var range = OcrSelection.TapRange(_hits, group, wordIndex, _mode == SelectionMode.Text);
        if (range is { } selected) SelectWords(selected.First, selected.Last);
        else SelectGroup(group);
    }

    private void SelectCharacters(OcrTextRange range)
    {
        var words = OcrSelection.Slice(_hits, range);
        var bounds = SelectionImage.WordBounds(words, _frame.Size);
        if (bounds.IsEmpty) return;
        Commit(new SelectionState
        {
            Mode = SelectionMode.Text,
            Bounds = bounds,
            FirstWord = range.First.WordIndex,
            LastWord = range.Last.WordIndex,
            CharacterRange = range,
            Text = OcrSelection.TextForRange(_hits, range, words),
            TextReady = true
        });
        SetStatus("Text selected. Choose an action or draw a new selection.");
    }

    private void SelectWords(int first, int last)
    {
        if (first < 0 || last < 0 || _hits.Count == 0) return;
        var low = Math.Min(first, last);
        var high = Math.Max(first, last);
        var bounds = SelectionImage.WordBounds(_hits.Skip(low).Take(high - low + 1)
            .Select(hit => hit.Word), _frame.Size);
        if (bounds.IsEmpty) return;
        Commit(new SelectionState
        {
            Mode = SelectionMode.Text,
            Bounds = bounds,
            FirstWord = low,
            LastWord = high,
            SelectedWords = Enumerable.Range(low, high - low + 1).ToHashSet(),
            Text = OcrSelection.TextBetween(_hits, low, high)
        });
        SetStatus("Text selected. Choose an action or draw a new selection.");
    }

    private void SelectSpatialWords(Rectangle bounds, IReadOnlyList<int> words)
    {
        bounds = Rectangle.Union(bounds, SelectionImage.WordBounds(words.Select(i => _hits[i].Word),
            _frame.Size));
        Commit(new SelectionState
        {
            Mode = SelectionMode.Text,
            Bounds = bounds,
            SelectedWords = words.ToHashSet(),
            Text = OcrSelection.TextForIndices(_hits, words),
            TextReady = true
        });
        SetStatus("Text selected from the area. Choose a text or image action.");
    }

    private void SelectShape(Rectangle bounds, Point[]? polygon, bool autoClassify = false)
    {
        if (bounds.Width < 8 || bounds.Height < 8)
        {
            SetStatus("Draw a larger selection.");
            return;
        }
        var ocrCrop = SelectionImage.CropRawBgra(_frame, bounds, polygon, whiteOutside: polygon is not null);
        var selection = new SelectionState
        {
            Mode = autoClassify ? SelectionMode.Rectangle : _mode,
            Bounds = bounds,
            Polygon = polygon,
            OcrRawCrop = ocrCrop,
            AutoClassify = autoClassify
        };
        Commit(selection);
        SetStatus("Image selected. Reading text in the crop…");
        _ = RecognizeSelectionAsync(selection, ocrCrop, _selectionVersion);
    }

    private async Task RecognizeSelectionAsync(SelectionState selection,
        (byte[] Bgra, int Width, int Height, int Stride) crop, int version)
    {
        try
        {
            var document = await _cropOcr.RecognizeRawAsync(crop.Bgra, crop.Width, crop.Height, crop.Stride,
                _captureCancellation.Token);
            RunOnUi(() =>
            {
                if (version != _selectionVersion || !ReferenceEquals(selection, _selection)) return;
                selection.Text = document.Text.Trim();
                selection.TextReady = true;
                selection.OcrRawCrop = null;
                if (selection.AutoClassify && selection.Text.Length > 0)
                    selection.Mode = SelectionMode.Text;
                SetStatus(selection.Text.Length > 0
                    ? "Text recognized in the area. Choose a text or image action."
                    : "No text found. Rectangle selected for image actions.");
                Invalidate();
            });
        }
        catch (OperationCanceledException) { }
        catch (Exception ex)
        {
            RunOnUi(() => SetStatus($"Crop OCR unavailable: {ex.Message}"));
        }
    }

    private async Task RecognizeAtPointAsync(Point point, int version)
    {
        try
        {
            SetStatus("Checking for small text at that point…");
            var area = Rectangle.Intersect(new Rectangle(Point.Empty, _frame.Size),
                new Rectangle(point.X - 120, point.Y - 55, 240, 110));
            var crop = SelectionImage.CropRawBgra(_frame, area);
            var result = await _cropOcr.RecognizeRawAsync(crop.Bgra, crop.Width, crop.Height, crop.Stride,
                _captureCancellation.Token, includeCharacters: true);
            RunOnUi(() =>
            {
                if (version != _selectionVersion) return;
                var merged = new OcrDocumentBuilder(new OcrDocument("", _lines));
                merged.Add(result, area);
                _lines = merged.Build().Lines;
                RebuildTextTargets();
                var wordIndex = FindWordAt(point);
                var groupIndex = FindGroupAt(point, wordIndex);
                if (groupIndex >= 0)
                {
                    var group = _groups[groupIndex];
                    if (wordIndex < 0)
                        wordIndex = group.WordIndices.MinBy(index =>
                            DistanceSquared(point, CenterOf(WordRectangle(_hits[index].Word))));
                    SelectAtPoint(group, wordIndex, point);
                }
                else SetStatus("No text at that point. Drag around it to select the image.");
                Invalidate();
            });
        }
        catch (OperationCanceledException) { }
        catch (Exception ex)
        {
            RunOnUi(() => SetStatus($"Small-text OCR unavailable: {ex.Message}"));
        }
    }

    private void RunOnUi(Action action)
    {
        if (IsDisposed || !IsHandleCreated) return;
        try { BeginInvoke((MethodInvoker)(() => { if (!IsDisposed) action(); })); }
        catch (InvalidOperationException) { }
    }

    private void Commit(SelectionState selection)
    {
        SaveHistory();
        _selection = selection;
        _selectionVersion++;
        UpdateActions();
        Invalidate();
    }

    private void Undo()
    {
        if (_history.Count == 0) return;
        _selection = _history.Pop();
        _keyboardAnchor = null;
        _selectionVersion++;
        UpdateActions();
        if (_selection is { TextReady: false, OcrRawCrop: { } pendingCrop } pending)
            _ = RecognizeSelectionAsync(pending, pendingCrop, _selectionVersion);
        SetStatus(_selection is null ? "Selection undone." : "Previous selection restored.");
        Invalidate();
    }

    private void ClearSelection()
    {
        if (_selection is null) return;
        SaveHistory();
        _selection = null;
        _keyboardAnchor = null;
        _selectionVersion++;
        UpdateActions();
        SetStatus("Selection cleared. Draw or tap again.");
        Invalidate();
    }

    private void SaveHistory()
    {
        const int limit = 10;
        if (_history.Count >= limit)
        {
            var recent = _history.Take(limit - 1).Reverse().ToArray();
            _history.Clear();
            foreach (var item in recent) _history.Push(item);
        }
        _history.Push(_selection);
    }

    private void PositionToolbar()
    {
        var topLeft = new Point(14, 14);
        if (_mode != SelectionMode.Smart || _qrTargets.Length == 0)
        {
            _toolbar.Location = topLeft;
            return;
        }

        var right = Math.Max(14, ClientSize.Width - _toolbar.Width - 14);
        var bottom = Math.Max(14, ClientSize.Height - _toolbar.Height - 14);
        Point[] locations = [topLeft, new(right, 14), new(14, bottom), new(right, bottom)];
        _toolbar.Location = locations.FirstOrDefault(location => !_qrTargets.Any(target =>
            target.Bounds.IntersectsWith(new Rectangle(location, _toolbar.Size))), topLeft);
    }

    private void UpdateActions()
    {
        var qr = _selection?.QrCode;
        _actions.Visible = _selection is not null && qr is null;
        _qrPreview.Text = qr?.Text ?? "";
        _openQrLink.Visible = qr is not null && SelectionActions.GetWebLink(qr.Text) is not null;
        _qrActions.Visible = qr is not null;
        PositionActions();
    }

    private void PositionActions()
    {
        if (_selection is null) return;
        Control panel = _selection.QrCode is null ? _actions : _qrActions;
        var area = _selection.Bounds;
        var x = Math.Clamp(area.Left + (area.Width - panel.Width) / 2, 10,
            Math.Max(10, ClientSize.Width - panel.Width - 10));
        var below = area.Bottom + 12;
        var y = below + panel.Height <= ClientSize.Height - 10
            ? below : Math.Max(68, area.Top - panel.Height - 12);
        panel.Location = new Point(x, Math.Min(y, ClientSize.Height - panel.Height - 10));
        panel.BringToFront();
    }

    private void ExecuteAction(SelectionActionKind kind)
    {
        if (_selection is null) { SetStatus("Select text or an image first."); return; }
        try
        {
            var current = _selection;
            var result = SelectionActions.Execute(kind,
                new SelectionPayload(current.Text, () => SelectionImage.CropBitmap(_frame, current.Bounds, current.Polygon)),
                _settings, this);
            SetStatus(result.Message);
            if (result.CloseSurface) Close();
        }
        catch (Exception ex) { SetStatus($"Action failed: {ex.Message}"); }
    }

    private void RebuildTextTargets()
    {
        _hits = OcrSelection.Flatten(new OcrDocument("", _lines));
        if (_focusedWord >= 0 && _focusedWord < _hits.Count)
            _focusedCharacter = Math.Min(_focusedCharacter, OcrSelection.CharacterCount(_hits[_focusedWord].Word) - 1);
        _hitIndex = new OcrHitIndex(_hits);
        _groups = TextLayout.Build(_hits);
        _wordGroups = new int[_hits.Count];
        Array.Fill(_wordGroups, -1);
        for (var group = 0; group < _groups.Count; group++)
            foreach (var index in _groups[group].WordIndices)
                _wordGroups[index] = group;
    }

    private int FindWordAt(Point point, bool extendHorizontally = false) =>
        _hitIndex.WordAt(point, extendHorizontally);

    private int FindGroupAt(Point point, int wordIndex)
    {
        if (wordIndex >= 0) return _wordGroups[wordIndex];
        var best = -1;
        var bestArea = long.MaxValue;
        for (var i = 0; i < _groups.Count; i++)
        {
            var bounds = _groups[i].Bounds;
            var area = (long)bounds.Width * bounds.Height;
            bounds.Inflate(3, 3);
            if (!bounds.Contains(point) || area >= bestArea) continue;
            best = i;
            bestArea = area;
        }
        return best;
    }

    private static Rectangle WordRectangle(OcrWord word) => BoundsRectangle(word.Bounds);

    private Rectangle HoverCharacterBounds(OcrTextPosition? position)
    {
        if (position is not { } target || target.WordIndex < 0 || target.WordIndex >= _hits.Count)
            return Rectangle.Empty;
        var bounds = BoundsRectangle(OcrSelection.SelectedBounds(_hits[target.WordIndex].Word,
            target.CharacterIndex, target.CharacterIndex));
        bounds.Inflate(3, 3);
        return bounds;
    }

    private static Rectangle BoundsRectangle(PixelBounds bounds) => Rectangle.FromLTRB(
        (int)Math.Floor(bounds.X), (int)Math.Floor(bounds.Y),
        (int)Math.Ceiling(bounds.X + bounds.Width),
        (int)Math.Ceiling(bounds.Y + bounds.Height));

    private static Point CenterOf(Rectangle bounds) =>
        new(bounds.Left + bounds.Width / 2, bounds.Top + bounds.Height / 2);

    private Point Clamp(Point point) => new(Math.Clamp(point.X, 0, Math.Max(0, ClientSize.Width - 1)),
        Math.Clamp(point.Y, 0, Math.Max(0, ClientSize.Height - 1)));

    private static int DistanceSquared(Point first, Point last) =>
        (first.X - last.X) * (first.X - last.X) + (first.Y - last.Y) * (first.Y - last.Y);

    private static bool IsTap(Point first, Point last) => DistanceSquared(first, last) < 16;

    private void SetStatus(string message) => AccessibleDescription = message;

    protected override void OnKeyDown(KeyEventArgs e)
    {
        if (e.KeyCode == Keys.Escape) { Close(); e.Handled = true; }
        else if (_qrPreview.Focused) { base.OnKeyDown(e); return; }
        else if (e.Control && e.KeyCode == Keys.Z) { Undo(); e.Handled = true; }
        else if (e.KeyCode is Keys.Delete or Keys.Back) { ClearSelection(); e.Handled = true; }
        else if (e.KeyCode == Keys.A) { SetMode(SelectionMode.Smart); e.Handled = true; }
        else if (e.KeyCode == Keys.T) { SetMode(SelectionMode.Text); e.Handled = true; }
        else if (e.KeyCode == Keys.R) { SetMode(SelectionMode.Rectangle); e.Handled = true; }
        else if (e.KeyCode == Keys.L) { SetMode(SelectionMode.Lasso); e.Handled = true; }
        else if (e.KeyCode == Keys.Q && _mode == SelectionMode.Smart && _qrTargets.Length > 0)
        {
            var selected = Array.IndexOf(_qrTargets, _selection?.QrCode);
            SelectQrCode(_qrTargets[(selected + 1) % _qrTargets.Length]);
            _copyQrContents.Select();
            e.Handled = true;
        }
        else if ((_mode is SelectionMode.Smart or SelectionMode.Text) && _hits.Count > 0
            && e.KeyCode is Keys.Left or Keys.Right or Keys.Up or Keys.Down)
        {
            ActiveControl = null;
            Focus();
            var step = e.KeyCode is Keys.Left or Keys.Up ? -1 : 1;
            var oldPosition = _focusedWord < 0 ? new OcrTextPosition(0, 0)
                : new OcrTextPosition(_focusedWord, _focusedCharacter);
            OcrTextPosition next;
            if (_focusedWord < 0) next = oldPosition;
            else if (_mode == SelectionMode.Text && (e.KeyCode is Keys.Left or Keys.Right))
                next = OcrSelection.MoveCharacter(_hits, oldPosition, step);
            else
            {
                var index = Math.Clamp(_focusedWord + step, 0, _hits.Count - 1);
                next = new OcrTextPosition(index, Math.Min(_focusedCharacter,
                    OcrSelection.CharacterCount(_hits[index].Word) - 1));
            }
            _focusedWord = next.WordIndex;
            _focusedCharacter = next.CharacterIndex;
            if (e.Shift && _mode == SelectionMode.Text)
            {
                _keyboardAnchor ??= oldPosition;
                SelectCharacters(OcrTextRange.Between(_keyboardAnchor.Value, next));
            }
            else if (e.Shift && _selection?.Mode == SelectionMode.Text)
                SelectWords(_selection.FirstWord, _focusedWord);
            else _keyboardAnchor = null;
            var word = _hits[_focusedWord].Word;
            var text = _mode == SelectionMode.Text && word.Characters is { } characters
                ? characters[_focusedCharacter].Text : word.Text;
            SetStatus($"{(_mode == SelectionMode.Text ? "Character" : "Word")}: {text}. Press Enter to select.");
            Invalidate();
            e.Handled = true;
        }
        else if (_mode is SelectionMode.Smart or SelectionMode.Text && _focusedWord >= 0 && e.KeyCode is Keys.Enter or Keys.Space && ActiveControl is not Button)
        {
            if (_mode == SelectionMode.Text)
            {
                var position = new OcrTextPosition(_focusedWord, _focusedCharacter);
                _keyboardAnchor = position;
                SelectCharacters(OcrTextRange.Between(position, position));
            }
            else SelectWords(_focusedWord, _focusedWord);
            e.Handled = true;
        }
        base.OnKeyDown(e);
    }

    protected override void OnResize(EventArgs e)
    {
        base.OnResize(e);
        if (_qrActions is null) return;
        _toolbar.Width = Math.Min(314, Math.Max(200, ClientSize.Width - 28));
        _actions.Width = Math.Min(690, Math.Max(240, ClientSize.Width - 20));
        _actions.Height = ClientSize.Width < 700 ? 92 : 52;
        _qrActions.Width = Math.Min(458, Math.Max(272, ClientSize.Width - 20));
        PositionToolbar();
        PositionActions();
    }

    protected override void Dispose(bool disposing)
    {
        if (disposing && !_resourcesDisposed)
        {
            _resourcesDisposed = true;
            _captureCancellation.Cancel();
            _captureCancellation.Dispose();
            _frameRawBgra = null;
            _framePng = null;
            _frame.Dispose();
            _shadedFrame.Dispose();
            _selectedBrush.Dispose();
            _qrEdgePen.Dispose();
            _qrBorderPen.Dispose();
            _qrActivePen.Dispose();
            _outlineOuterPen.Dispose();
            _outlineInnerPen.Dispose();
            _lassoPen.Dispose();
            _buttonFont.Dispose();
        }
        base.Dispose(disposing);
    }
}
