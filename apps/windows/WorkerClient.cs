using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Text.Json;
using System.Threading.Tasks;

namespace iPhoneRawBackup;

public sealed class ConnectedDevice
{
    public string udid { get; set; } = "";
    public uint device_id { get; set; }
    public string name { get; set; } = "";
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

    public void Send(object command)
    {
        var json = JsonSerializer.Serialize(command);
        _process.StandardInput.WriteLine(json);
        _process.StandardInput.Flush();
    }

    public static List<ConnectedDevice> ListDevices(string workerExePath)
    {
        using var proc = Process.Start(new ProcessStartInfo
        {
            FileName = workerExePath,
            Arguments = "--list-devices",
            UseShellExecute = false,
            RedirectStandardOutput = true,
            CreateNoWindow = true,
        });
        if (proc is null) return new();
        var output = proc.StandardOutput.ReadToEnd();
        proc.WaitForExit();
        return JsonSerializer.Deserialize<List<ConnectedDevice>>(output) ?? new();
    }

    public void Dispose()
    {
        try { Send(new { type = "shutdown" }); } catch { }
        try { if (!_process.HasExited) _process.Kill(); } catch { }
        _process.Dispose();
    }
}
