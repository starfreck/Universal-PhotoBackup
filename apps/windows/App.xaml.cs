using Microsoft.UI.Xaml;
using System;
using System.IO;
using System.Runtime.InteropServices;

namespace UniversalPhotoBackup;

public partial class App : Application
{
    private Window? _window;

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern int MessageBoxW(IntPtr hWnd, string text, string caption, uint type);

    public App()
    {
        UnhandledException += (_, e) =>
        {
            LogAndShowError(e.Exception, e.Message);
            e.Handled = true;
        };
        InitializeComponent();
    }

    protected override void OnLaunched(LaunchActivatedEventArgs args)
    {
        try
        {
            _window = new MainWindow();
            _window.Activate();
        }
        catch (Exception ex)
        {
            LogAndShowError(ex, ex.Message);
        }
    }

    private static void LogAndShowError(Exception? ex, string message)
    {
        var detail = $"{DateTime.UtcNow:O}\n{message}\n{ex}\n\n";
        try
        {
            var dir = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "iphone-backup");
            Directory.CreateDirectory(dir);
            File.AppendAllText(Path.Combine(dir, "crash.log"), detail);
        }
        catch { }
        try
        {
            MessageBoxW(IntPtr.Zero, ex?.ToString() ?? message, "Universal PhotoBackup Error", 0x10);
        }
        catch { }
    }
}
