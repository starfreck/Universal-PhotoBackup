using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Text;
using System.Text.Json;
using System.Threading.Tasks;

namespace UniversalPhotoBackup;

public sealed class ConnectedDevice
{
    public string udid { get; set; } = "";
    public uint device_id { get; set; }
    public string name { get; set; } = "";
    public string device_class { get; set; } = "iPhone";
    public string connection { get; set; } = "usb";
    public string platform { get; set; } = "ios";

    public bool IsAndroid =>
        string.Equals(platform, "android", StringComparison.OrdinalIgnoreCase)
        || string.Equals(device_class, "Android", StringComparison.OrdinalIgnoreCase)
        || udid.StartsWith("android:", StringComparison.Ordinal);
}

public sealed class WorkerClient : IDisposable
{
    private readonly Process _process;

    public event Action<JsonDocument>? OnEvent;

    public WorkerClient(string workerExePath)
    {
        _process = new Process
        {
            StartInfo = new ProcessStartInfo
            {
                FileName = workerExePath,
                UseShellExecute = false,
                RedirectStandardInput = true,
                RedirectStandardOutput = true,
                StandardInputEncoding = new UTF8Encoding(false),
                StandardOutputEncoding = Encoding.UTF8,
                CreateNoWindow = true,
            }
        };
        _process.Start();
        _ = Task.Run(ReadLoopAsync);
    }

    private async Task ReadLoopAsync()
    {
        while (true)
        {
            var line = await _process.StandardOutput.ReadLineAsync();
            if (line is null) break;
            try
            {
                var doc = JsonDocument.Parse(line);
                OnEvent?.Invoke(doc);
            }
            catch { }
        }
    }

    private readonly object _writeLock = new();

    public void Send(object command)
    {
        var json = JsonSerializer.Serialize(command);
        lock (_writeLock)
        {
            _process.StandardInput.WriteLine(json);
            _process.StandardInput.Flush();
        }
    }

    public static List<ConnectedDevice> ListDevices(string workerExePath, bool allowWifi = false)
    {
        try
        {
            using var proc = Process.Start(new ProcessStartInfo
            {
                FileName = workerExePath,
                Arguments = allowWifi ? "--list-devices --allow-wifi" : "--list-devices",
                UseShellExecute = false,
                RedirectStandardOutput = true,
                StandardOutputEncoding = Encoding.UTF8,
                CreateNoWindow = true,
            });
            if (proc is null) return new();
            var output = proc.StandardOutput.ReadToEnd();
            proc.WaitForExit();
            if (proc.ExitCode != 0 || string.IsNullOrWhiteSpace(output)) return new();
            return JsonSerializer.Deserialize<List<ConnectedDevice>>(output) ?? new();
        }
        catch
        {
            return new();
        }
    }

    public void Dispose()
    {
        try { Send(new { type = "shutdown" }); } catch { }
        try { if (!_process.HasExited) _process.Kill(); } catch { }
        _process.Dispose();
    }
}
