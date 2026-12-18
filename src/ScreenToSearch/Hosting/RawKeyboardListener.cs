using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Windows.Forms;

namespace screen_to_search;

// Receives physical keyboard events even when a fullscreen game uses Raw Input
// instead of the normal window message path. The low-level hook remains the
// primary path because it can suppress and replay a short shortcut tap.
internal sealed class RawKeyboardListener : NativeWindow, IDisposable
{
    private const int WmInput = 0x00FF;
    private const uint RidInput = 0x10000003;
    private const uint RimTypeKeyboard = 1;
    private const ushort RiKeyBreak = 0x0001;
    private const uint RidevInputSink = 0x00000100;
    private const uint RidevRemove = 0x00000001;

    private static readonly uint HeaderSize = (uint)Marshal.SizeOf<RawInputHeader>();
    private static readonly uint RawInputSize = (uint)Marshal.SizeOf<RawInput>();
    private static readonly uint DeviceSize = (uint)Marshal.SizeOf<RawInputDevice>();
    private static readonly int FlagsOffset = (int)HeaderSize + 2;
    private static readonly int VKeyOffset = (int)HeaderSize + 6;

    private readonly Action<uint, bool> _keyChanged;
    private bool _registered;
    private IntPtr _buffer;
    private uint _bufferSize;

    public RawKeyboardListener(Action<uint, bool> keyChanged, bool startEnabled = true)
    {
        _keyChanged = keyChanged;
        _bufferSize = Math.Max(64u, RawInputSize);
        _buffer = Marshal.AllocHGlobal((int)_bufferSize);
        CreateHandle(new CreateParams
        {
            Caption = "Screen to Search keyboard listener",
            Style = unchecked((int)0x80000000), // WS_POPUP, initially hidden
            ExStyle = 0x00000080 // WS_EX_TOOLWINDOW
        });
        if (startEnabled && !TryRegister())
        {
            var error = Marshal.GetLastWin32Error();
            DestroyHandle();
            Marshal.FreeHGlobal(_buffer);
            _buffer = IntPtr.Zero;
            throw new Win32Exception(error, "Could not register background keyboard input.");
        }
    }

    public void SetEnabled(bool enabled)
    {
        if (enabled == _registered) return;
        if (enabled) TryRegister();
        else Unregister();
    }

    private bool TryRegister()
    {
        var device = new RawInputDevice
        {
            UsagePage = 0x01,
            Usage = 0x06,
            Flags = RidevInputSink,
            Target = Handle
        };
        if (!RegisterRawInputDevices([device], 1, DeviceSize))
            return false;
        _registered = true;
        return true;
    }

    private void Unregister()
    {
        if (!_registered) return;
        var device = new RawInputDevice
        {
            UsagePage = 0x01,
            Usage = 0x06,
            Flags = RidevRemove,
            Target = IntPtr.Zero
        };
        RegisterRawInputDevices([device], 1, DeviceSize);
        _registered = false;
    }

    protected override void WndProc(ref Message message)
    {
        if (message.Msg == WmInput)
        {
            // Single P/Invoke fast path into our preallocated buffer (no second query or PtrToStructure boxing).
            var size = _bufferSize;
            var received = GetRawInputData(message.LParam, RidInput, _buffer, ref size, HeaderSize);
            if (received == uint.MaxValue)
            {
                var needed = 0u;
                if (GetRawInputData(message.LParam, RidInput, IntPtr.Zero, ref needed, HeaderSize) == 0 && needed > _bufferSize)
                {
                    var next = Marshal.AllocHGlobal(checked((int)needed));
                    Marshal.FreeHGlobal(_buffer);
                    _buffer = next;
                    _bufferSize = needed;
                    size = needed;
                    received = GetRawInputData(message.LParam, RidInput, _buffer, ref size, HeaderSize);
                }
            }

            if (received != uint.MaxValue && received >= RawInputSize)
            {
                var type = (uint)Marshal.ReadInt32(_buffer, 0);
                if (type == RimTypeKeyboard)
                {
                    var vKey = (ushort)Marshal.ReadInt16(_buffer, VKeyOffset);
                    if (vKey != 0xFF)
                    {
                        var flags = (ushort)Marshal.ReadInt16(_buffer, FlagsOffset);
                        _keyChanged(vKey, (flags & RiKeyBreak) == 0);
                    }
                }
            }
        }
        base.WndProc(ref message);
    }

    public void Dispose()
    {
        Unregister();
        DestroyHandle();
        if (_buffer != IntPtr.Zero)
        {
            Marshal.FreeHGlobal(_buffer);
            _buffer = IntPtr.Zero;
            _bufferSize = 0;
        }
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct RawInputDevice
    {
        public ushort UsagePage;
        public ushort Usage;
        public uint Flags;
        public IntPtr Target;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct RawInputHeader
    {
        public uint Type;
        public uint Size;
        public IntPtr Device;
        public IntPtr Parameter;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct RawKeyboard
    {
        public ushort MakeCode;
        public ushort Flags;
        public ushort Reserved;
        public ushort VirtualKey;
        public uint Message;
        public uint ExtraInformation;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct RawInput
    {
        public RawInputHeader Header;
        public RawKeyboard Keyboard;
    }

    [DllImport("user32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool RegisterRawInputDevices(RawInputDevice[] devices,
        uint deviceCount, uint deviceSize);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern uint GetRawInputData(IntPtr rawInput, uint command, IntPtr data,
        ref uint size, uint headerSize);
}
