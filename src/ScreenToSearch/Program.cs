using System.IO;
using System.Threading;
using System.Windows.Forms;

namespace screen_to_search;

internal static class Program
{
    [STAThread]
    private static int Main(string[] args)
    {
        // Headless out-of-process OCR worker: skip WinForms initialization completely for <30ms spawn.
        if (args.Length >= 3 && args[0] == "--ocr-worker" && int.TryParse(args[2], out var parentPid))
        {
            return OcrWorkerHost.Run(args[1], parentPid);
        }

        Application.SetHighDpiMode(HighDpiMode.PerMonitorV2);
        Application.EnableVisualStyles();
        Application.SetCompatibleTextRenderingDefault(false);

        if (args.Length > 0 && args[0] == "--ocr-lifecycle-selftest")
        {
            var report = args.Length > 1 ? args[1]
                : Path.Combine(AppContext.BaseDirectory, "ocr-lifecycle-report.json");
            return RunWithMessageLoop(() => OcrLifecycleSelfTest.RunAsync(report));
        }
        if (args.Length > 0 && args[0] == "--stage0-selftest")
        {
            var report = args.Length > 1 ? args[1]
                : Path.Combine(AppContext.BaseDirectory, "stage0-report.json");
            return RunWithMessageLoop(() => StageZeroSelfTest.RunAsync(report));
        }
        if (args.Length > 0 && args[0] == "--stage2-selftest")
        {
            var report = args.Length > 1 ? args[1]
                : Path.Combine(AppContext.BaseDirectory, "stage2-report.json");
            return RunWithMessageLoop(() => StageTwoSelfTest.RunAsync(report));
        }
        if (args.Length >= 3 && args[0] == "--ocr-image-report")
        {
            return RunWithMessageLoop(() => OcrQualityProbe.RunAsync(args[1], args[2]));
        }

        using var instanceMutex = new Mutex(false, @"Local\CircleToSearchForWindows.Singleton.5f238b73");
        if (!instanceMutex.WaitOne(0))
        {
            ResidentHost.NotifyFirstInstanceAsync().GetAwaiter().GetResult();
            return 0;
        }

        try
        {
            using var host = new ResidentHost(AppSettings.Load());
            Application.Run(host);
            return 0;
        }
        catch (Exception ex)
        {
            MessageBox.Show($"Screen to Search could not start: {ex.Message}", "Screen to Search",
                MessageBoxButtons.OK, MessageBoxIcon.Error);
            return 1;
        }
        finally
        {
            try { instanceMutex.ReleaseMutex(); } catch (ApplicationException) { }
        }
    }

    private static int RunWithMessageLoop(Func<Task<int>> work)
    {
        var exitCode = 1;
        var context = new ApplicationContext();
        var syncContext = new WindowsFormsSynchronizationContext();
        SynchronizationContext.SetSynchronizationContext(syncContext);
        syncContext.Post(async _ =>
        {
            try { exitCode = await work(); }
            finally
            {
                NeuralOcrService.Shutdown();
                context.ExitThread();
            }
        }, null);
        Application.Run(context);
        return exitCode;
    }
}
