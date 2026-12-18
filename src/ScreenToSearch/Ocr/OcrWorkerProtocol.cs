using System.IO;
using System.Runtime.InteropServices;

namespace screen_to_search;

internal static class OcrWorkerProtocol
{
    public const byte ReqShutdown = 0;
    public const byte ReqRecognizeEncoded = 1;
    public const byte ReqRecognizeRawShared = 2;

    public const byte ResPartialDocument = 1;
    public const byte ResFinalDocument = 2;
    public const byte ResCanceled = 3;
    public const byte ResError = 4;

    public static void WriteDocument(BinaryWriter writer, OcrDocument doc)
    {
        writer.Write(doc.Text);
        writer.Write(doc.Lines.Count);
        foreach (var line in doc.Lines)
        {
            writer.Write(line.Text);
            WriteBounds(writer, line.Bounds);
            writer.Write(line.Words.Count);
            foreach (var word in line.Words)
            {
                writer.Write(word.Text);
                WriteBounds(writer, word.Bounds);
                writer.Write(word.SpaceBefore.HasValue ? (byte)(word.SpaceBefore.Value ? 2 : 1) : (byte)0);
                if (word.Characters is { Count: > 0 } chars)
                {
                    writer.Write(chars.Count);
                    foreach (var ch in chars)
                    {
                        writer.Write(ch.Text);
                        WriteBounds(writer, ch.Bounds);
                    }
                }
                else
                {
                    writer.Write(0);
                }
            }
        }
    }

    public static OcrDocument ReadDocument(BinaryReader reader)
    {
        var text = reader.ReadString();
        var lineCount = reader.ReadInt32();
        var lines = new OcrLine[lineCount];
        for (var l = 0; l < lineCount; l++)
        {
            var lineText = reader.ReadString();
            var lineBounds = ReadBounds(reader);
            var wordCount = reader.ReadInt32();
            var words = new OcrWord[wordCount];
            for (var w = 0; w < wordCount; w++)
            {
                var wordText = reader.ReadString();
                var wordBounds = ReadBounds(reader);
                var spaceTag = reader.ReadByte();
                bool? spaceBefore = spaceTag == 0 ? null : spaceTag == 2;
                var charCount = reader.ReadInt32();
                OcrCharacter[]? chars = null;
                if (charCount > 0)
                {
                    chars = new OcrCharacter[charCount];
                    for (var c = 0; c < charCount; c++)
                    {
                        var charText = reader.ReadString();
                        var charBounds = ReadBounds(reader);
                        chars[c] = new OcrCharacter(charText, charBounds);
                    }
                }
                words[w] = new OcrWord(wordText, wordBounds, spaceBefore, chars);
            }
            lines[l] = new OcrLine(lineText, lineBounds, words);
        }
        return new OcrDocument(text, lines);
    }

    private static void WriteBounds(BinaryWriter writer, PixelBounds bounds)
    {
        writer.Write(bounds.X);
        writer.Write(bounds.Y);
        writer.Write(bounds.Width);
        writer.Write(bounds.Height);
    }

    private static PixelBounds ReadBounds(BinaryReader reader) =>
        new(reader.ReadDouble(), reader.ReadDouble(), reader.ReadDouble(), reader.ReadDouble());
}

internal static class ProcessMemory
{
    public static void TrimWorkingSet()
    {
        try
        {
            SetProcessWorkingSetSizeEx(GetCurrentProcess(), new IntPtr(-1), new IntPtr(-1), 0);
        }
        catch { }
    }

    [DllImport("kernel32.dll")]
    private static extern IntPtr GetCurrentProcess();

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool SetProcessWorkingSetSizeEx(IntPtr process, IntPtr minSize, IntPtr maxSize, uint flags);
}
