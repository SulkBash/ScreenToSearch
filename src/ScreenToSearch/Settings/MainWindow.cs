using System.ComponentModel;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Runtime.InteropServices;
using System.Windows.Forms;

namespace screen_to_search;

internal sealed class MainWindow : Form, IMessageFilter
{
    private const int WmKeyDown = 0x0100;
    private const int WmKeyUp = 0x0101;
    private const int WmSysKeyDown = 0x0104;
    private const int WmSysKeyUp = 0x0105;
    private const int WmNcLButtonDown = 0x00A1;
    private const int HtCaption = 2;

    private static readonly Color BgWindow = Color.FromArgb(11, 14, 19);       // #0B0E13
    private static readonly Color BgCard = Color.FromArgb(21, 27, 35);         // #151B23
    private static readonly Color BorderCard = Color.FromArgb(40, 51, 65);     // #283341
    private static readonly Color BgField = Color.FromArgb(27, 34, 44);        // #1B222C
    private static readonly Color BgFieldHover = Color.FromArgb(34, 46, 60);   // #222E3C
    private static readonly Color BgFieldPress = Color.FromArgb(43, 60, 82);   // #2B3C52
    private static readonly Color BorderField = Color.FromArgb(53, 65, 81);    // #354151
    private static readonly Color BorderHover = Color.FromArgb(102, 135, 183); // #6687B7
    private static readonly Color Ink = Color.FromArgb(242, 246, 252);         // #F2F6FC
    private static readonly Color Secondary = Color.FromArgb(198, 210, 226);   // #C6D2E2
    private static readonly Color Muted = Color.FromArgb(146, 157, 173);       // #929DAD
    private static readonly Color Accent = Color.FromArgb(156, 195, 255);      // #9CC3FF

    private static readonly (string Name, string Code)[] Languages =
    [
        ("English", "en"), ("Spanish", "es"), ("French", "fr"),
        ("German", "de"), ("Portuguese", "pt"), ("Italian", "it"),
        ("Japanese", "ja"), ("Korean", "ko"), ("Chinese (Simplified)", "zh-CN"),
        ("Arabic", "ar"), ("Hindi", "hi"), ("Russian", "ru")
    ];

    private static readonly (string Name, string Code)[] SearchEngines =
    [
        ("Google", "google"), ("Bing", "bing"), ("DuckDuckGo", "duckduckgo")
    ];

    private readonly AppSettings _settings;
    private readonly DarkButton _shortcutRecordButton;
    private readonly DarkButton _shortcutRemoveButton;
    private readonly Label _statusText;
    private readonly Label _thresholdText;
    private readonly DarkSlider _holdSlider;
    private readonly DarkToggleSwitch _startupToggle;
    private readonly DarkComboBox _searchBox;
    private readonly DarkComboBox _languageBox;
    private readonly Image? _logoImage;
    private readonly Icon _windowIcon;
    private readonly ToolTip _toolTip = new();

    private bool _initializing = true;
    private bool _recordingShortcut;
    private ShortcutBinding? _pendingShortcut;
    private bool _filterAdded;

    public event Action? SettingsChanged;
    public event Action<bool>? ShortcutRecordingChanged;

    internal MainWindow(AppSettings settings)
    {
        _settings = settings;
        _windowIcon = ResidentHost.CreateTrayIcon();
        _logoImage = ResidentHost.LoadLogoImage();

        Text = "Settings";
        Icon = _windowIcon;
        FormBorderStyle = FormBorderStyle.None;
        StartPosition = FormStartPosition.CenterScreen;
        BackColor = BgWindow;
        ForeColor = Ink;
        Font = new Font("Segoe UI", 10f);
        ClientSize = new Size(690, 440);
        MinimumSize = new Size(630, 430);
        MaximumSize = new Size(760, 650);
        DoubleBuffered = true;
        KeyPreview = true;

        // Custom caption bar (44px)
        var titleBar = new Panel
        {
            Dock = DockStyle.Top,
            Height = 44,
            BackColor = BgWindow
        };
        titleBar.MouseDown += (_, e) =>
        {
            if (e.Button == MouseButtons.Left)
            {
                ReleaseCapture();
                SendMessage(Handle, WmNcLButtonDown, (IntPtr)HtCaption, IntPtr.Zero);
            }
        };

        var titleLabel = new Label
        {
            Text = "Settings",
            Font = new Font("Segoe UI Semibold", 18f),
            ForeColor = Ink,
            BackColor = Color.Transparent,
            AutoSize = true,
            Location = new Point(28, 7)
        };
        titleLabel.MouseDown += (_, e) =>
        {
            if (e.Button == MouseButtons.Left)
            {
                ReleaseCapture();
                SendMessage(Handle, WmNcLButtonDown, (IntPtr)HtCaption, IntPtr.Zero);
            }
        };

        var closeBtn = new CaptionButton(isClose: true)
        {
            AccessibleName = "Close",
            Dock = DockStyle.Right,
            Width = 46
        };
        closeBtn.Click += (_, _) => Close();

        var minBtn = new CaptionButton(isClose: false)
        {
            AccessibleName = "Minimize",
            Dock = DockStyle.Right,
            Width = 46
        };
        minBtn.Click += (_, _) => WindowState = FormWindowState.Minimized;

        titleBar.Controls.Add(titleLabel);
        titleBar.Controls.Add(minBtn);
        titleBar.Controls.Add(closeBtn);
        Controls.Add(titleBar);

        // Body layout: two equal rounded cards
        var body = new TableLayoutPanel
        {
            Dock = DockStyle.Fill,
            BackColor = BgWindow,
            Padding = new Padding(22, 16, 22, 22),
            ColumnCount = 3,
            RowCount = 1
        };
        body.ColumnStyles.Add(new ColumnStyle(SizeType.Percent, 50f));
        body.ColumnStyles.Add(new ColumnStyle(SizeType.Absolute, 16f));
        body.ColumnStyles.Add(new ColumnStyle(SizeType.Percent, 50f));
        body.RowStyles.Add(new RowStyle(SizeType.Percent, 100f));

        // Left Card: Activation
        var leftCard = new RoundedCard { Dock = DockStyle.Fill, Padding = new Padding(20) };
        var leftHeader = new Panel { Dock = DockStyle.Top, Height = 38, BackColor = Color.Transparent };
        leftHeader.Controls.Add(new Label
        {
            Text = "Activation",
            Font = new Font("Segoe UI Semibold", 14f),
            ForeColor = Ink,
            AutoSize = true,
            Location = new Point(0, 4)
        });
        if (_logoImage is not null)
        {
            leftHeader.Controls.Add(new PictureBox
            {
                Image = _logoImage,
                SizeMode = PictureBoxSizeMode.Zoom,
                Size = new Size(32, 32),
                Dock = DockStyle.Right,
                BackColor = Color.Transparent,
                AccessibleName = "Screen to Search logo"
            });
        }

        var shortcutHeader = new Panel { Dock = DockStyle.Top, Height = 32, BackColor = Color.Transparent, Margin = new Padding(0, 12, 0, 0) };
        shortcutHeader.Controls.Add(new Label
        {
            Text = "Shortcut key",
            Font = new Font("Segoe UI Semibold", 9.75f),
            ForeColor = Secondary,
            AutoSize = true,
            Location = new Point(0, 6)
        });
        _shortcutRemoveButton = new DarkButton("Remove")
        {
            Size = new Size(72, 28),
            Dock = DockStyle.Right,
            Font = new Font("Segoe UI Semibold", 9f)
        };
        _shortcutRemoveButton.Click += (_, _) => RemoveShortcut();
        shortcutHeader.Controls.Add(_shortcutRemoveButton);

        _shortcutRecordButton = new DarkButton("")
        {
            Dock = DockStyle.Top,
            Height = 40,
            Font = new Font("Segoe UI Semibold", 9.75f)
        };
        _shortcutRecordButton.Click += (_, _) => StartShortcutRecording();

        _statusText = new Label
        {
            Dock = DockStyle.Top,
            AutoSize = true,
            MaximumSize = new Size(270, 0),
            ForeColor = Muted,
            Font = new Font("Segoe UI", 9f),
            Padding = new Padding(0, 8, 0, 0),
            Visible = false
        };

        var holdHeader = new Panel { Dock = DockStyle.Top, Height = 26, BackColor = Color.Transparent };
        holdHeader.Controls.Add(new Label
        {
            Text = "Hold duration",
            Font = new Font("Segoe UI Semibold", 9.75f),
            ForeColor = Secondary,
            AutoSize = true,
            Location = new Point(0, 4)
        });
        _thresholdText = new Label
        {
            Text = "350 ms",
            Font = new Font("Segoe UI Semibold", 9f),
            ForeColor = Accent,
            AutoSize = true,
            Dock = DockStyle.Right,
            TextAlign = ContentAlignment.MiddleRight
        };
        holdHeader.Controls.Add(_thresholdText);

        _holdSlider = new DarkSlider
        {
            Dock = DockStyle.Top,
            Height = 28,
            Minimum = 200,
            Maximum = 1000,
            Step = 50,
            Value = Math.Clamp(settings.HoldMilliseconds, 200, 1000)
        };
        _holdSlider.ValueChanged += (_, _) => ThresholdChanged();

        var divider = new Panel
        {
            Dock = DockStyle.Top,
            Height = 1,
            BackColor = Color.FromArgb(44, 57, 73)
        };

        var startupRow = new Panel { Dock = DockStyle.Top, Height = 44, BackColor = Color.Transparent, Cursor = Cursors.Hand };
        _startupToggle = new DarkToggleSwitch
        {
            Location = new Point(0, 9),
            Size = new Size(43, 25),
            Checked = StartupRegistration.IsEnabled(),
            AccessibleName = "Launch at sign-in"
        };
        _startupToggle.CheckedChanged += (_, _) => StartupChanged();
        var startupTitle = new Label
        {
            Text = "Launch at sign-in",
            Font = new Font("Segoe UI Semibold", 9.75f),
            ForeColor = Secondary,
            AutoSize = true,
            Location = new Point(56, 3),
            Cursor = Cursors.Hand
        };
        var startupSub = new Label
        {
            Text = "Keep the app ready in the tray",
            Font = new Font("Segoe UI", 9f),
            ForeColor = Muted,
            AutoSize = true,
            Location = new Point(56, 22),
            Cursor = Cursors.Hand
        };
        void ToggleStartup(object? s, EventArgs e) => _startupToggle.Checked = !_startupToggle.Checked;
        startupRow.Click += ToggleStartup;
        startupTitle.Click += ToggleStartup;
        startupSub.Click += ToggleStartup;
        startupRow.Controls.Add(_startupToggle);
        startupRow.Controls.Add(startupTitle);
        startupRow.Controls.Add(startupSub);

        // WinForms DockStyle.Top stacks bottom-to-top in Add order
        leftCard.Controls.Add(startupRow);
        leftCard.Controls.Add(Spacer(18));
        leftCard.Controls.Add(divider);
        leftCard.Controls.Add(Spacer(20));
        leftCard.Controls.Add(_holdSlider);
        leftCard.Controls.Add(Spacer(8));
        leftCard.Controls.Add(holdHeader);
        leftCard.Controls.Add(Spacer(18));
        leftCard.Controls.Add(_statusText);
        leftCard.Controls.Add(_shortcutRecordButton);
        leftCard.Controls.Add(Spacer(8));
        leftCard.Controls.Add(shortcutHeader);
        leftCard.Controls.Add(Spacer(14));
        leftCard.Controls.Add(leftHeader);

        // Right Card: Text and search
        var rightCard = new RoundedCard { Dock = DockStyle.Fill, Padding = new Padding(20) };
        var rightTitle = new Label
        {
            Text = "Text and search",
            Font = new Font("Segoe UI Semibold", 14f),
            ForeColor = Ink,
            Dock = DockStyle.Top,
            Height = 32
        };
        var ocrHeading = new Label
        {
            Text = "Read text with",
            Font = new Font("Segoe UI Semibold", 9.75f),
            ForeColor = Secondary,
            Dock = DockStyle.Top,
            Height = 22
        };
        var ocrDesc = new Label
        {
            Text = "Automatic multilingual OCR (PP-OCRv6)",
            Font = new Font("Segoe UI", 9f),
            ForeColor = Muted,
            Dock = DockStyle.Top,
            Height = 24
        };
        var searchHeading = new Label
        {
            Text = "Search with",
            Font = new Font("Segoe UI Semibold", 9.75f),
            ForeColor = Secondary,
            Dock = DockStyle.Top,
            Height = 22
        };
        _searchBox = new DarkComboBox { Dock = DockStyle.Top, Height = 38 };
        foreach (var (name, code) in SearchEngines)
            _searchBox.Items.Add(new ChoiceItem(name, code));
        _searchBox.SelectedIndex = Math.Max(0, Array.FindIndex(SearchEngines, x => x.Code == settings.SearchEngine));
        _searchBox.SelectedIndexChanged += (_, _) => SearchChanged();

        var langHeading = new Label
        {
            Text = "Translate to",
            Font = new Font("Segoe UI Semibold", 9.75f),
            ForeColor = Secondary,
            Dock = DockStyle.Top,
            Height = 22
        };
        _languageBox = new DarkComboBox { Dock = DockStyle.Top, Height = 38 };
        foreach (var (name, code) in Languages)
            _languageBox.Items.Add(new ChoiceItem(name, code));
        _languageBox.SelectedIndex = Math.Max(0, Array.FindIndex(Languages, x => x.Code == settings.Language));
        _languageBox.SelectedIndexChanged += (_, _) => LanguageChanged();

        rightCard.Controls.Add(_languageBox);
        rightCard.Controls.Add(Spacer(6));
        rightCard.Controls.Add(langHeading);
        rightCard.Controls.Add(Spacer(16));
        rightCard.Controls.Add(_searchBox);
        rightCard.Controls.Add(Spacer(6));
        rightCard.Controls.Add(searchHeading);
        rightCard.Controls.Add(Spacer(14));
        rightCard.Controls.Add(ocrDesc);
        rightCard.Controls.Add(Spacer(4));
        rightCard.Controls.Add(ocrHeading);
        rightCard.Controls.Add(Spacer(18));
        rightCard.Controls.Add(rightTitle);

        body.Controls.Add(leftCard, 0, 0);
        body.Controls.Add(rightCard, 2, 0);
        Controls.Add(body);
        body.BringToFront();

        _thresholdText.Text = $"{_holdSlider.Value} ms";
        UpdateShortcutDisplay();
        _initializing = false;

        Deactivate += (_, _) => FinishShortcutRecording(null);
        VisibleChanged += (_, _) => { if (!Visible) FinishShortcutRecording(null); };
    }

    private static Panel Spacer(int height) => new() { Dock = DockStyle.Top, Height = height, BackColor = Color.Transparent };

    protected override void OnHandleCreated(EventArgs e)
    {
        base.OnHandleCreated(e);
        var dark = 1;
        if (DwmSetWindowAttribute(Handle, 20, ref dark, sizeof(int)) != 0)
            DwmSetWindowAttribute(Handle, 19, ref dark, sizeof(int));
        var roundedCorners = 2;
        DwmSetWindowAttribute(Handle, 33, ref roundedCorners, sizeof(int));
    }

    protected override void OnPaint(PaintEventArgs e)
    {
        base.OnPaint(e);
        using var border = new Pen(BorderCard, 1);
        e.Graphics.DrawRectangle(border, 0, 0, ClientSize.Width - 1, ClientSize.Height - 1);
    }

    private void LanguageChanged()
    {
        if (_initializing || _languageBox.SelectedItem is not ChoiceItem item) return;
        _settings.Language = item.Code;
        _settings.Save();
    }

    private void SearchChanged()
    {
        if (_initializing || _searchBox.SelectedItem is not ChoiceItem item) return;
        _settings.SearchEngine = item.Code;
        _settings.Save();
    }

    private void StartShortcutRecording()
    {
        if (_recordingShortcut) return;
        _recordingShortcut = true;
        _pendingShortcut = null;
        if (!_filterAdded)
        {
            Application.AddMessageFilter(this);
            _filterAdded = true;
        }
        ShortcutRecordingChanged?.Invoke(true);
        _shortcutRecordButton.Text = "Press shortcut…";
        _shortcutRemoveButton.Enabled = false;
        ShowStatus("Press a key or key combination. Esc cancels.");
        _shortcutRecordButton.Focus();
    }

    public bool PreFilterMessage(ref Message m)
    {
        if (!_recordingShortcut || !Visible) return false;
        if (m.Msg is WmKeyDown or WmSysKeyDown)
        {
            var vk = (uint)(m.WParam.ToInt64() & 0xFFFF);
            if (vk == 0x1B) // Escape
            {
                FinishShortcutRecording(null);
                return true;
            }
            var modifiers = CurrentModifiers();
            var shortcut = new ShortcutBinding(vk, modifiers);
            if (!shortcut.IsEnabled || !shortcut.IsValid) return true;
            _pendingShortcut = shortcut;
            _shortcutRecordButton.Text = shortcut.DisplayName;
            ShowStatus("Release the key to save this shortcut.");
            return true;
        }
        if (m.Msg is WmKeyUp or WmSysKeyUp)
        {
            var vk = (uint)(m.WParam.ToInt64() & 0xFFFF);
            if (_pendingShortcut is { } shortcut && vk == shortcut.Key)
                FinishShortcutRecording(shortcut);
            return true;
        }
        return false;
    }

    private static ShortcutModifiers CurrentModifiers()
    {
        var modifiers = ShortcutModifiers.None;
        if ((GetAsyncKeyState(0x11) & 0x8000) != 0) modifiers |= ShortcutModifiers.Control;
        if ((GetAsyncKeyState(0x12) & 0x8000) != 0) modifiers |= ShortcutModifiers.Alt;
        if ((GetAsyncKeyState(0x10) & 0x8000) != 0) modifiers |= ShortcutModifiers.Shift;
        if ((GetAsyncKeyState(0x5B) & 0x8000) != 0 || (GetAsyncKeyState(0x5C) & 0x8000) != 0)
            modifiers |= ShortcutModifiers.Windows;
        return modifiers;
    }

    private void FinishShortcutRecording(ShortcutBinding? shortcut)
    {
        if (!_recordingShortcut) return;
        _recordingShortcut = false;
        _pendingShortcut = null;
        if (_filterAdded)
        {
            Application.RemoveMessageFilter(this);
            _filterAdded = false;
        }
        if (shortcut is { } selected)
        {
            _settings.Shortcut = selected;
            _settings.Save();
            SettingsChanged?.Invoke();
        }
        ShowStatus(null);
        UpdateShortcutDisplay();
        ShortcutRecordingChanged?.Invoke(false);
    }

    private void RemoveShortcut()
    {
        if (_recordingShortcut) FinishShortcutRecording(null);
        _settings.Shortcut = ShortcutBinding.Disabled;
        _settings.Save();
        UpdateShortcutDisplay();
        ShowStatus(null);
        SettingsChanged?.Invoke();
    }

    private void UpdateShortcutDisplay()
    {
        var label = _settings.Shortcut.IsEnabled ? _settings.Shortcut.DisplayName : "Set shortcut";
        _shortcutRecordButton.Text = label;
        _toolTip.SetToolTip(_shortcutRecordButton, label);
        _shortcutRemoveButton.Enabled = _settings.Shortcut.IsEnabled;
    }

    private void ShowStatus(string? message)
    {
        _statusText.Text = message ?? "";
        _statusText.Visible = message is not null;
    }

    private void ThresholdChanged()
    {
        if (_initializing) return;
        _settings.HoldMilliseconds = _holdSlider.Value;
        _thresholdText.Text = $"{_settings.HoldMilliseconds} ms";
        _settings.Save();
    }

    private void StartupChanged()
    {
        if (_initializing) return;
        try
        {
            var enabled = _startupToggle.Checked;
            StartupRegistration.SetEnabled(enabled);
            _settings.LaunchAtSignIn = enabled;
            _settings.Save();
            ShowStatus(null);
        }
        catch (Exception ex)
        {
            ShowStatus($"Could not update sign-in setting: {ex.Message}");
            _initializing = true;
            _startupToggle.Checked = StartupRegistration.IsEnabled();
            _initializing = false;
        }
    }

    protected override void Dispose(bool disposing)
    {
        if (disposing)
        {
            if (_filterAdded)
            {
                Application.RemoveMessageFilter(this);
                _filterAdded = false;
            }
            _toolTip.Dispose();
            _logoImage?.Dispose();
            _windowIcon.Dispose();
        }
        base.Dispose(disposing);
    }

    [DllImport("dwmapi.dll")]
    private static extern int DwmSetWindowAttribute(IntPtr hwnd, int attribute, ref int value, int valueSize);
    [DllImport("user32.dll")]
    private static extern bool ReleaseCapture();
    [DllImport("user32.dll")]
    private static extern IntPtr SendMessage(IntPtr hWnd, int msg, IntPtr wParam, IntPtr lParam);
    [DllImport("user32.dll")]
    private static extern short GetAsyncKeyState(int key);

    private sealed record ChoiceItem(string Name, string Code)
    {
        public override string ToString() => Name;
    }

    private static GraphicsPath RoundedRect(Rectangle bounds, int radius)
    {
        var path = new GraphicsPath();
        var d = radius * 2;
        path.AddArc(bounds.X, bounds.Y, d, d, 180, 90);
        path.AddArc(bounds.Right - d, bounds.Y, d, d, 270, 90);
        path.AddArc(bounds.Right - d, bounds.Bottom - d, d, d, 0, 90);
        path.AddArc(bounds.X, bounds.Bottom - d, d, d, 90, 90);
        path.CloseFigure();
        return path;
    }

    private sealed class RoundedCard : Panel
    {
        public RoundedCard()
        {
            BackColor = BgCard;
            DoubleBuffered = true;
            SetStyle(ControlStyles.UserPaint | ControlStyles.AllPaintingInWmPaint | ControlStyles.ResizeRedraw, true);
        }

        protected override void OnPaintBackground(PaintEventArgs e)
        {
            using var bg = new SolidBrush(BgWindow);
            e.Graphics.FillRectangle(bg, ClientRectangle);
            e.Graphics.SmoothingMode = SmoothingMode.AntiAlias;
            var rect = new Rectangle(0, 0, Width - 1, Height - 1);
            using var path = RoundedRect(rect, 14);
            using var fill = new SolidBrush(BgCard);
            using var pen = new Pen(BorderCard, 1);
            e.Graphics.FillPath(fill, path);
            e.Graphics.DrawPath(pen, path);
        }
    }

    private sealed class CaptionButton : Control
    {
        private readonly bool _isClose;
        private bool _hover;
        private bool _pressed;

        public CaptionButton(bool isClose)
        {
            _isClose = isClose;
            BackColor = BgWindow;
            SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.UserPaint | ControlStyles.OptimizedDoubleBuffer, true);
            TabStop = false;
        }

        protected override void OnMouseEnter(EventArgs e) { _hover = true; Invalidate(); base.OnMouseEnter(e); }
        protected override void OnMouseLeave(EventArgs e) { _hover = false; _pressed = false; Invalidate(); base.OnMouseLeave(e); }
        protected override void OnMouseDown(MouseEventArgs e) { if (e.Button == MouseButtons.Left) { _pressed = true; Invalidate(); } base.OnMouseDown(e); }
        protected override void OnMouseUp(MouseEventArgs e) { _pressed = false; Invalidate(); base.OnMouseUp(e); }

        protected override void OnPaint(PaintEventArgs e)
        {
            var g = e.Graphics;
            var bg = _isClose && _hover ? Color.FromArgb(183, 46, 50)
                : _pressed ? Color.FromArgb(51, 64, 82)
                : _hover ? Color.FromArgb(36, 43, 53) : BgWindow;
            using var brush = new SolidBrush(bg);
            g.FillRectangle(brush, ClientRectangle);
            g.SmoothingMode = SmoothingMode.AntiAlias;
            using var pen = new Pen(Ink, 1.3f);
            var cx = Width / 2;
            var cy = Height / 2;
            if (_isClose)
            {
                g.DrawLine(pen, cx - 5, cy - 5, cx + 5, cy + 5);
                g.DrawLine(pen, cx + 5, cy - 5, cx - 5, cy + 5);
            }
            else
            {
                g.DrawLine(pen, cx - 5, cy, cx + 5, cy);
            }
        }
    }

    private sealed class DarkButton : Control
    {
        private bool _hover;
        private bool _pressed;

        public DarkButton(string text)
        {
            Text = text;
            Cursor = Cursors.Hand;
            SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.UserPaint | ControlStyles.OptimizedDoubleBuffer | ControlStyles.ResizeRedraw, true);
        }

        protected override void OnTextChanged(EventArgs e) { Invalidate(); base.OnTextChanged(e); }
        protected override void OnEnabledChanged(EventArgs e) { Invalidate(); base.OnEnabledChanged(e); }
        protected override void OnGotFocus(EventArgs e) { Invalidate(); base.OnGotFocus(e); }
        protected override void OnLostFocus(EventArgs e) { Invalidate(); base.OnLostFocus(e); }
        protected override void OnMouseEnter(EventArgs e) { _hover = true; Invalidate(); base.OnMouseEnter(e); }
        protected override void OnMouseLeave(EventArgs e) { _hover = false; _pressed = false; Invalidate(); base.OnMouseLeave(e); }
        protected override void OnMouseDown(MouseEventArgs e) { if (e.Button == MouseButtons.Left) { _pressed = true; Invalidate(); } base.OnMouseDown(e); }
        protected override void OnMouseUp(MouseEventArgs e) { _pressed = false; Invalidate(); base.OnMouseUp(e); }

        protected override void OnPaint(PaintEventArgs e)
        {
            var g = e.Graphics;
            using var parentBg = new SolidBrush(BgCard);
            g.FillRectangle(parentBg, ClientRectangle);
            g.SmoothingMode = SmoothingMode.AntiAlias;
            var rect = new Rectangle(0, 0, Width - 1, Height - 1);
            using var path = RoundedRect(rect, 9);
            var fillColor = !Enabled ? Color.FromArgb(24, 30, 39)
                : _pressed ? BgFieldPress : _hover ? BgFieldHover : BgField;
            var borderColor = Focused ? Color.FromArgb(135, 174, 238)
                : _hover && Enabled ? BorderHover : BorderField;
            using var fill = new SolidBrush(fillColor);
            using var pen = new Pen(borderColor, 1);
            g.FillPath(fill, path);
            g.DrawPath(pen, path);
            TextRenderer.DrawText(g, Text, Font, Rectangle.Inflate(ClientRectangle, -8, 0),
                Enabled ? Ink : Color.FromArgb(115, 126, 140),
                TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter | TextFormatFlags.EndEllipsis);
        }
    }

    private sealed class DarkSlider : Control
    {
        private int _value = 350;
        private bool _dragging;

        [DesignerSerializationVisibility(DesignerSerializationVisibility.Hidden)]
        public int Minimum { get; set; } = 200;
        [DesignerSerializationVisibility(DesignerSerializationVisibility.Hidden)]
        public int Maximum { get; set; } = 1000;
        [DesignerSerializationVisibility(DesignerSerializationVisibility.Hidden)]
        public int Step { get; set; } = 50;
        public event EventHandler? ValueChanged;

        [DesignerSerializationVisibility(DesignerSerializationVisibility.Hidden)]
        public int Value
        {
            get => _value;
            set
            {
                var clamped = Math.Clamp(value, Minimum, Maximum);
                if (Step > 0) clamped = Minimum + (int)Math.Round((clamped - Minimum) / (double)Step) * Step;
                clamped = Math.Clamp(clamped, Minimum, Maximum);
                if (clamped == _value) return;
                _value = clamped;
                Invalidate();
                ValueChanged?.Invoke(this, EventArgs.Empty);
            }
        }

        public DarkSlider()
        {
            Cursor = Cursors.Hand;
            SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.UserPaint | ControlStyles.OptimizedDoubleBuffer | ControlStyles.ResizeRedraw, true);
        }

        protected override void OnMouseDown(MouseEventArgs e)
        {
            if (e.Button != MouseButtons.Left) return;
            _dragging = true;
            Focus();
            SetFromX(e.X);
            base.OnMouseDown(e);
        }

        protected override void OnMouseMove(MouseEventArgs e)
        {
            if (_dragging) SetFromX(e.X);
            base.OnMouseMove(e);
        }

        protected override void OnMouseUp(MouseEventArgs e)
        {
            _dragging = false;
            base.OnMouseUp(e);
        }

        protected override void OnKeyDown(KeyEventArgs e)
        {
            if (e.KeyCode is Keys.Left or Keys.Down) { Value -= Step; e.Handled = true; }
            else if (e.KeyCode is Keys.Right or Keys.Up) { Value += Step; e.Handled = true; }
            base.OnKeyDown(e);
        }

        private void SetFromX(int x)
        {
            var pad = 10;
            var usable = Math.Max(1, Width - pad * 2);
            var ratio = Math.Clamp((x - pad) / (double)usable, 0, 1);
            Value = Minimum + (int)Math.Round(ratio * (Maximum - Minimum));
        }

        protected override void OnPaint(PaintEventArgs e)
        {
            var g = e.Graphics;
            using var bg = new SolidBrush(BgCard);
            g.FillRectangle(bg, ClientRectangle);
            g.SmoothingMode = SmoothingMode.AntiAlias;
            var pad = 10;
            var cy = Height / 2;
            var trackW = Math.Max(1, Width - pad * 2);
            var ratio = (Value - Minimum) / (double)Math.Max(1, Maximum - Minimum);
            var thumbX = pad + (int)Math.Round(ratio * trackW);

            using var trackBg = new SolidBrush(Color.FromArgb(54, 66, 82));
            using var trackFill = new SolidBrush(Color.FromArgb(109, 164, 245));
            using var bgPath = RoundedRect(new Rectangle(pad, cy - 2, trackW, 4), 2);
            g.FillPath(trackBg, bgPath);
            if (thumbX > pad + 4)
            {
                using var fillPath = RoundedRect(new Rectangle(pad, cy - 2, thumbX - pad, 4), 2);
                g.FillPath(trackFill, fillPath);
            }

            var thumbRect = new Rectangle(thumbX - 9, cy - 9, 18, 18);
            using var thumbFill = new SolidBrush(Color.FromArgb(236, 244, 255));
            using var thumbBorder = new Pen(Color.FromArgb(141, 185, 252), 2);
            g.FillEllipse(thumbFill, thumbRect);
            g.DrawEllipse(thumbBorder, thumbRect);
        }
    }

    private sealed class DarkToggleSwitch : Control
    {
        private bool _checked;
        public event EventHandler? CheckedChanged;

        [DesignerSerializationVisibility(DesignerSerializationVisibility.Hidden)]
        public bool Checked
        {
            get => _checked;
            set
            {
                if (_checked == value) return;
                _checked = value;
                Invalidate();
                CheckedChanged?.Invoke(this, EventArgs.Empty);
            }
        }

        public DarkToggleSwitch()
        {
            Cursor = Cursors.Hand;
            SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.UserPaint | ControlStyles.OptimizedDoubleBuffer, true);
        }

        protected override void OnClick(EventArgs e) { Checked = !Checked; base.OnClick(e); }
        protected override void OnKeyDown(KeyEventArgs e)
        {
            if (e.KeyCode is Keys.Space or Keys.Enter) { Checked = !Checked; e.Handled = true; }
            base.OnKeyDown(e);
        }

        protected override void OnPaint(PaintEventArgs e)
        {
            var g = e.Graphics;
            using var bg = new SolidBrush(BgCard);
            g.FillRectangle(bg, ClientRectangle);
            g.SmoothingMode = SmoothingMode.AntiAlias;
            var trackRect = new Rectangle(0, 0, Width - 1, Height - 1);
            using var path = RoundedRect(trackRect, Height / 2);
            using var trackBrush = new SolidBrush(_checked ? Color.FromArgb(77, 130, 213) : Color.FromArgb(57, 68, 83));
            g.FillPath(trackBrush, path);
            var thumbX = _checked ? Width - 22 : 3;
            using var thumbBrush = new SolidBrush(_checked ? Color.White : Color.FromArgb(220, 229, 242));
            g.FillEllipse(thumbBrush, thumbX, 3, 19, 19);
        }
    }

    private sealed class DarkComboBox : ComboBox
    {
        private const int WmPaint = 0x000F;
        private bool _hover;

        public DarkComboBox()
        {
            DropDownStyle = ComboBoxStyle.DropDownList;
            DrawMode = DrawMode.OwnerDrawFixed;
            FlatStyle = FlatStyle.Flat;
            BackColor = BgField;
            ForeColor = Ink;
            Font = new Font("Segoe UI", 10f);
            ItemHeight = 32;
            Cursor = Cursors.Hand;
        }

        protected override void OnMouseEnter(EventArgs e) { _hover = true; Invalidate(); base.OnMouseEnter(e); }
        protected override void OnMouseLeave(EventArgs e) { _hover = false; Invalidate(); base.OnMouseLeave(e); }
        protected override void OnGotFocus(EventArgs e) { Invalidate(); base.OnGotFocus(e); }
        protected override void OnLostFocus(EventArgs e) { Invalidate(); base.OnLostFocus(e); }
        protected override void OnSelectedIndexChanged(EventArgs e) { Invalidate(); base.OnSelectedIndexChanged(e); }
        protected override void OnDropDown(EventArgs e) { Invalidate(); base.OnDropDown(e); }
        protected override void OnDropDownClosed(EventArgs e) { Invalidate(); base.OnDropDownClosed(e); }

        protected override void WndProc(ref Message m)
        {
            base.WndProc(ref m);
            if (m.Msg != WmPaint) return;

            using var g = Graphics.FromHwnd(Handle);
            g.SmoothingMode = SmoothingMode.AntiAlias;

            // Paint outer corners with card background so rounded edges sit cleanly on the card.
            using (var cardBg = new SolidBrush(BgCard))
                g.FillRectangle(cardBg, ClientRectangle);

            var rect = new Rectangle(0, 0, Width - 1, Height - 1);
            using var path = RoundedRect(rect, 9);
            var fillColor = DroppedDown ? BgFieldHover : _hover ? BgFieldHover : BgField;
            var borderColor = Focused ? Color.FromArgb(135, 174, 238)
                : _hover || DroppedDown ? BorderHover : BorderField;
            var borderWidth = Focused ? 1.5f : 1f;

            using (var fill = new SolidBrush(fillColor))
                g.FillPath(fill, path);
            using (var border = new Pen(borderColor, borderWidth))
                g.DrawPath(border, path);

            // Subtle divider line before the chevron button area.
            var sepX = Width - 35;
            using (var sep = new Pen(Color.FromArgb(48, 59, 73), 1f))
                g.DrawLine(sep, sepX, 8, sepX, Height - 8);

            // Crisp vector chevron (flips upward while dropdown is open).
            var cx = Width - 18f;
            var cy = Height / 2f;
            using (var chevron = new Pen(Color.FromArgb(168, 182, 201), 1.7f)
                   { StartCap = LineCap.Round, EndCap = LineCap.Round, LineJoin = LineJoin.Round })
            {
                if (DroppedDown)
                    g.DrawLines(chevron, [new PointF(cx - 4, cy + 2), new PointF(cx, cy - 2), new PointF(cx + 4, cy + 2)]);
                else
                    g.DrawLines(chevron, [new PointF(cx - 4, cy - 2), new PointF(cx, cy + 2), new PointF(cx + 4, cy - 2)]);
            }

            var label = SelectedItem?.ToString() ?? "";
            var textRect = new Rectangle(12, 0, Math.Max(1, Width - 48), Height);
            TextRenderer.DrawText(g, label, Font, textRect, Ink,
                TextFormatFlags.Left | TextFormatFlags.VerticalCenter | TextFormatFlags.EndEllipsis);
        }

        protected override void OnDrawItem(DrawItemEventArgs e)
        {
            if (e.Index < 0) return;
            var selected = (e.State & DrawItemState.Selected) != 0;
            var bg = selected ? Color.FromArgb(49, 77, 114) : Color.FromArgb(28, 36, 47);
            using var brush = new SolidBrush(bg);
            e.Graphics.FillRectangle(brush, e.Bounds);
            var text = Items[e.Index]?.ToString() ?? "";
            TextRenderer.DrawText(e.Graphics, text, Font, Rectangle.Inflate(e.Bounds, -10, 0),
                Ink, TextFormatFlags.Left | TextFormatFlags.VerticalCenter | TextFormatFlags.EndEllipsis);
        }
    }
}
