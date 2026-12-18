using System.Diagnostics;
using System.Drawing;
using System.Drawing.Imaging;
using System.IO;
using System.Runtime.InteropServices;
using System.Windows.Forms;

namespace screen_to_search;

internal sealed record MonitorInfo(string DeviceName, Rectangle PixelBounds, bool IsPrimary,
    uint DpiX, uint DpiY, uint RotationDegrees)
{
    public double ScaleX => DpiX / 96.0;
    public double ScaleY => DpiY / 96.0;
    public PointF PixelToLocalDip(Point physicalPixel) => new(
        (float)((physicalPixel.X - PixelBounds.X) / ScaleX),
        (float)((physicalPixel.Y - PixelBounds.Y) / ScaleY));
    public Point LocalDipToPixel(PointF localDip) => new(
        PixelBounds.X + (int)Math.Round(localDip.X * ScaleX),
        PixelBounds.Y + (int)Math.Round(localDip.Y * ScaleY));
}

internal sealed class MonitorFrame
{
    private byte[]? _png;

    public MonitorInfo Monitor { get; }
    public byte[]? RawBgra { get; }
    public int Width { get; }
    public int Height { get; }
    public int Stride { get; }
    public TimeSpan CaptureTime { get; }

    public MonitorFrame(MonitorInfo monitor, byte[] rawBgra, int width, int height, int stride, TimeSpan captureTime)
    {
        Monitor = monitor;
        RawBgra = rawBgra;
        Width = width;
        Height = height;
        Stride = stride;
        CaptureTime = captureTime;
    }

    public MonitorFrame(MonitorInfo monitor, byte[] png, TimeSpan captureTime)
    {
        Monitor = monitor;
        _png = png;
        Width = monitor.PixelBounds.Width;
        Height = monitor.PixelBounds.Height;
        Stride = Width * 4;
        CaptureTime = captureTime;
    }

    public byte[] Png => _png ??= EncodePng();

    private byte[] EncodePng()
    {
        if (RawBgra is null) return [];
        using var bitmap = CreateBitmapFromRaw(RawBgra, Width, Height, Stride);
        using var stream = new MemoryStream();
        bitmap.Save(stream, ImageFormat.Png);
        return stream.ToArray();
    }

    public static Bitmap CreateBitmapFromRaw(byte[] rawBgra, int width, int height, int stride)
    {
        var bitmap = new Bitmap(width, height, PixelFormat.Format32bppRgb);
        var data = bitmap.LockBits(new Rectangle(0, 0, width, height), ImageLockMode.WriteOnly, PixelFormat.Format32bppRgb);
        try
        {
            if (data.Stride == stride)
            {
                Marshal.Copy(rawBgra, 0, data.Scan0, height * stride);
            }
            else
            {
                var rowBytes = Math.Min(stride, Math.Abs(data.Stride));
                for (var y = 0; y < height; y++)
                    Marshal.Copy(rawBgra, y * stride, data.Scan0 + y * data.Stride, rowBytes);
            }
        }
        finally { bitmap.UnlockBits(data); }
        return bitmap;
    }
}

internal sealed class MonitorCaptureService
{
    private const uint Srccopy = 0x00CC0020;

    public IReadOnlyList<MonitorInfo> GetMonitors() => Screen.AllScreens.Select(CreateInfo).ToArray();

    public MonitorFrame Capture(MonitorInfo monitor)
    {
        var timer = Stopwatch.StartNew();
        var bounds = monitor.PixelBounds;
        var (raw, width, height, stride) = CaptureRawRegion(bounds);
        return new MonitorFrame(monitor, raw, width, height, stride, timer.Elapsed);
    }

    internal static (byte[] Bgra, int Width, int Height, int Stride) CaptureRawRegion(Rectangle bounds)
    {
        var width = bounds.Width;
        var height = bounds.Height;
        var stride = width * 4;
        var raw = new byte[height * stride];

        var screenDc = GetDC(IntPtr.Zero);
        if (screenDc == IntPtr.Zero)
            throw new InvalidOperationException("Could not acquire screen device context.");
        var memDc = IntPtr.Zero;
        var hBitmap = IntPtr.Zero;
        var oldObj = IntPtr.Zero;
        try
        {
            memDc = CreateCompatibleDC(screenDc);
            if (memDc == IntPtr.Zero)
                throw new InvalidOperationException("Could not create compatible device context.");

            var bmi = new BitmapInfo
            {
                Header = new BitmapInfoHeader
                {
                    Size = (uint)Marshal.SizeOf<BitmapInfoHeader>(),
                    Width = width,
                    Height = -height, // negative = top-down 32bpp BGRA
                    Planes = 1,
                    BitCount = 32,
                    Compression = 0 // BI_RGB
                }
            };

            hBitmap = CreateDIBSection(memDc, ref bmi, 0, out var bits, IntPtr.Zero, 0);
            if (hBitmap == IntPtr.Zero || bits == IntPtr.Zero)
                throw new InvalidOperationException("Could not allocate capture DIB section.");

            oldObj = SelectObject(memDc, hBitmap);
            if (!BitBlt(memDc, 0, 0, width, height, screenDc, bounds.X, bounds.Y, Srccopy))
                throw new InvalidOperationException($"Screen BitBlt failed ({Marshal.GetLastWin32Error()}).");

            Marshal.Copy(bits, raw, 0, raw.Length);
        }
        finally
        {
            if (oldObj != IntPtr.Zero && memDc != IntPtr.Zero) SelectObject(memDc, oldObj);
            if (hBitmap != IntPtr.Zero) DeleteObject(hBitmap);
            if (memDc != IntPtr.Zero) DeleteDC(memDc);
            ReleaseDC(IntPtr.Zero, screenDc);
        }

        return (raw, width, height, stride);
    }

    private static MonitorInfo CreateInfo(Screen screen)
    {
        var bounds = screen.Bounds;
        var center = new NativePoint(bounds.X + bounds.Width / 2, bounds.Y + bounds.Height / 2);
        var handle = MonitorFromPoint(center, 2);
        var result = GetDpiForMonitor(handle, 0, out var dpiX, out var dpiY);
        if (result != 0) { dpiX = 96; dpiY = 96; }

        // DEVMODEW is 220 bytes; dmSize is at byte 68, dmDisplayOrientation at 84.
        var mode = new byte[220];
        BitConverter.GetBytes((ushort)mode.Length).CopyTo(mode, 68);
        var rotation = EnumDisplaySettings(screen.DeviceName, -1, mode)
            ? BitConverter.ToUInt32(mode, 84) * 90u : 0u;
        return new MonitorInfo(screen.DeviceName, bounds, screen.Primary, dpiX, dpiY, rotation);
    }

    [StructLayout(LayoutKind.Sequential)]
    private readonly struct NativePoint(int x, int y)
    {
        public readonly int X = x;
        public readonly int Y = y;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct BitmapInfoHeader
    {
        public uint Size;
        public int Width;
        public int Height;
        public ushort Planes;
        public ushort BitCount;
        public uint Compression;
        public uint SizeImage;
        public int XPelsPerMeter;
        public int YPelsPerMeter;
        public uint ClrUsed;
        public uint ClrImportant;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct BitmapInfo
    {
        public BitmapInfoHeader Header;
        public uint Colors;
    }

    [DllImport("user32.dll")]
    private static extern IntPtr GetDC(IntPtr hwnd);
    [DllImport("user32.dll")]
    private static extern int ReleaseDC(IntPtr hwnd, IntPtr hdc);
    [DllImport("gdi32.dll")]
    private static extern IntPtr CreateCompatibleDC(IntPtr hdc);
    [DllImport("gdi32.dll")]
    private static extern bool DeleteDC(IntPtr hdc);
    [DllImport("gdi32.dll")]
    private static extern IntPtr SelectObject(IntPtr hdc, IntPtr obj);
    [DllImport("gdi32.dll")]
    private static extern bool DeleteObject(IntPtr obj);
    [DllImport("gdi32.dll", SetLastError = true)]
    private static extern bool BitBlt(IntPtr dst, int x, int y, int width, int height,
        IntPtr src, int srcX, int srcY, uint rop);
    [DllImport("gdi32.dll", SetLastError = true)]
    private static extern IntPtr CreateDIBSection(IntPtr hdc, ref BitmapInfo bmi, uint usage,
        out IntPtr bits, IntPtr section, uint offset);

    [DllImport("user32.dll")]
    private static extern IntPtr MonitorFromPoint(NativePoint point, uint flags);
    [DllImport("shcore.dll")]
    private static extern int GetDpiForMonitor(IntPtr monitor, int dpiType, out uint dpiX, out uint dpiY);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern bool EnumDisplaySettings(string deviceName, int modeNumber, [In, Out] byte[] devMode);
}
