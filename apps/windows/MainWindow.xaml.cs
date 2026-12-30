using Microsoft.UI.Dispatching;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Imaging;
using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Runtime.CompilerServices;
using System.Text.Json;
using System.Threading.Tasks;
using Windows.Storage.Pickers;
using WinRT.Interop;

namespace iPhoneRawBackup;

public sealed class MediaItemView : INotifyPropertyChanged
{
    private ImageSource? _thumbImage;
    private string _status;
    private string? _destName;

    public MediaItemView(string remotePath, string name, string type, ulong size, long mtimeSecs, string status, string? destName)
    {
        RemotePath = remotePath;
        Name = name;
        Type = type;
        Size = size;
        MtimeSecs = mtimeSecs;
        _status = status;
        _destName = destName;
    }

    public string RemotePath { get; }
    public string Name { get; }
    public string Type { get; }
    public ulong Size { get; }
    public long MtimeSecs { get; }
    public string SizeLabel => $"{Size:N0} B";

    public string Status
    {
        get => _status;
        set { _status = value; OnPropertyChanged(); OnPropertyChanged(nameof(StatusLabel)); }
    }

    public string? DestName
    {
        get => _destName;
        set { _destName = value; OnPropertyChanged(); }
    }

    public string StatusLabel => _status switch
    {
        "backed_up" => "Backed Up",
        "pending" => "Pending",
        "archived" => "On Disk Only",
        "failed" => "Failed",
        _ => _status
    };

    public ImageSource? ThumbImage
    {
        get => _thumbImage;
        set { _thumbImage = value; OnPropertyChanged(); }
    }

    public event PropertyChangedEventHandler? PropertyChanged;
    private void OnPropertyChanged([CallerMemberName] string? prop = null) =>
        PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(prop));
}

public sealed class DeviceConfigModel
{
    public string backup_dir { get; set; } = "";
    public bool auto_backup { get; set; }
    public bool include_videos { get; set; } = true;
    public bool include_aae { get; set; }
    public bool prune_orphan_aae { get; set; } = true;
    public bool date_prefix { get; set; }
}

public sealed partial class MainWindow : Window
{
    private readonly string _workerPath;
    private readonly string _configPath;
    private Dictionary<string, DeviceConfigModel> _configs = new();
    private List<ConnectedDevice> _devices = new();
    private WorkerClient? _worker;
    private readonly DispatcherQueueTimer _pollTimer;
    private string? _activeUdid;
    private string? _backupDir;
    private bool _isRunning;
    private bool _isVerifying;
    private double _completedBytes;
    private double _totalPendingBytes;
    private readonly Stopwatch _transferWatch = new();
    private bool _autoBackup;
    private bool _includeVideos = true;
    private bool _includeAae;
    private bool _pruneOrphanAae = true;
    private bool _datePrefix;
    private readonly List<MediaItemView> _items = new();
    private List<MediaItemView> _filtered = new();
    private readonly HashSet<string> _requestedThumbs = new();
    private MediaItemView? _selectedItem;

    public MainWindow()
    {
        InitializeComponent();
        Title = "Universal PhotoBackup";
        try
        {
            var icoPath = Path.Combine(AppContext.BaseDirectory, "Assets", "app.ico");
            if (File.Exists(icoPath))
            {
                AppWindow.SetIcon(icoPath);
            }
        }
        catch { }
        try
        {
            ExtendsContentIntoTitleBar = true;
            SetTitleBar(AppTitleBar);
        }
        catch { }
        try
        {
            if (Microsoft.UI.Composition.SystemBackdrops.MicaController.IsSupported())
            {
                SystemBackdrop = new MicaBackdrop();
            }
        }
        catch { }
        _workerPath = Path.Combine(AppContext.BaseDirectory, "backup-worker.exe");
        var cfgDir = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "iphone-backup");
        Directory.CreateDirectory(cfgDir);
        _configPath = Path.Combine(cfgDir, "devices.json");
        LoadConfigs();
        UpdateFolderGateUI();

        _pollTimer = DispatcherQueue.CreateTimer();
        _pollTimer.Interval = TimeSpan.FromMilliseconds(2500);
        _pollTimer.Tick += async (_, _) => await RefreshDevicesAsync();
        _pollTimer.Start();
        _ = RefreshDevicesAsync();
    }

    private void LoadConfigs()
    {
        try
        {
            if (File.Exists(_configPath))
            {
                _configs = JsonSerializer.Deserialize<Dictionary<string, DeviceConfigModel>>(File.ReadAllText(_configPath)) ?? new();
            }
        }
        catch { _configs = new(); }
    }

    private void SaveConfigs()
    {
        if (_activeUdid is not null)
        {
            _configs[_activeUdid] = new DeviceConfigModel
            {
                backup_dir = _backupDir ?? "",
                auto_backup = _autoBackup,
                include_videos = _includeVideos,
                include_aae = _includeAae,
                prune_orphan_aae = _pruneOrphanAae,
                date_prefix = _datePrefix,
            };
        }
        try { File.WriteAllText(_configPath, JsonSerializer.Serialize(_configs)); } catch { }
    }

    private void ApplyConfig(string udid)
    {
        if (_configs.TryGetValue(udid, out var cfg))
        {
            _backupDir = string.IsNullOrEmpty(cfg.backup_dir) ? null : cfg.backup_dir;
            _autoBackup = cfg.auto_backup;
            _includeVideos = cfg.include_videos;
            _includeAae = cfg.include_aae;
            _pruneOrphanAae = cfg.prune_orphan_aae;
            _datePrefix = cfg.date_prefix;
        }
        else
        {
            _backupDir = null;
            _autoBackup = false;
            _includeVideos = true;
            _includeAae = false;
            _pruneOrphanAae = true;
            _datePrefix = false;
        }
        UpdateFolderGateUI();
    }

    private string ActiveDeviceName() =>
        _devices.FirstOrDefault(d => d.udid == _activeUdid)?.name ?? "Universal PhotoBackup";

    private void UpdateFolderGateUI()
    {
        if (ImportBtn is null || EmptyState is null) return;
        var hasDevice = _activeUdid is not null;
        var hasFolder = hasDevice && !string.IsNullOrEmpty(_backupDir);

        DeviceHeaderTitle.Text = hasDevice ? ActiveDeviceName() : "Universal PhotoBackup";
        DeviceHeaderSubtitle.Text = hasFolder
            ? _backupDir!
            : (hasDevice ? "Choose a locked backup folder to get started" : "Connect an iPhone or iPad via USB");
        TitleSubtitle.Text = hasFolder ? $"- {Path.GetFileName(_backupDir)}" : "";

        ImportBtn.IsEnabled = hasFolder;
        VerifyBtn.IsEnabled = hasFolder;
        ScanBtn.IsEnabled = hasFolder;
        BackupBtn.IsEnabled = hasFolder;
        if (!hasFolder) BackupSelectedBtn.Visibility = Visibility.Collapsed;
        FilterBar.Visibility = hasFolder ? Visibility.Visible : Visibility.Collapsed;
        PhotoGrid.Visibility = hasFolder && LayoutToggle.IsChecked != true ? Visibility.Visible : Visibility.Collapsed;
        PhotoTable.Visibility = hasFolder && LayoutToggle.IsChecked == true ? Visibility.Visible : Visibility.Collapsed;
        UpdateEmptyState();
    }

    private async void OnChooseFolderClick(object sender, RoutedEventArgs e)
    {
        if (_activeUdid is null) return;
        var picker = new FolderPicker();
        picker.FileTypeFilter.Add("*");
        InitializeWithWindow.Initialize(picker, WindowNative.GetWindowHandle(this));
        var folder = await picker.PickSingleFolderAsync();
        if (folder is null) return;
        var (ok, err) = await TryLockFolderAsync(folder.Path, _activeUdid);
        if (ok)
        {
            _backupDir = folder.Path;
            SaveConfigs();
            UpdateFolderGateUI();
            OnScanClick(this, new RoutedEventArgs());
        }
        else
        {
            StatusBanner.Severity = InfoBarSeverity.Error;
            StatusBanner.Title = "Folder Lock Error";
            StatusBanner.Message = err ?? "Cannot lock folder";
            StatusBanner.IsOpen = true;
        }
    }

    private async Task RefreshDevicesAsync()
    {
        var list = await Task.Run(() => WorkerClient.ListDevices(_workerPath));
        if (list.Select(d => d.udid).SequenceEqual(_devices.Select(d => d.udid))) return;

        _devices = list;
        NavView.MenuItems.Clear();
        foreach (var dev in _devices)
        {
            var glyph = string.Equals(dev.device_class, "iPad", StringComparison.OrdinalIgnoreCase)
                ? "\uE70A"
                : "\uE8EA";
            NavView.MenuItems.Add(new NavigationViewItem
            {
                Content = dev.name,
                Icon = new FontIcon { Glyph = glyph },
                Tag = dev.udid,
            });
        }
        if (_activeUdid is null && _devices.Count > 0)
        {
            _activeUdid = _devices[0].udid;
            Title = $"{_devices[0].name} - Universal PhotoBackup";
            ApplyConfig(_activeUdid);
        }
        if (_activeUdid is not null && _worker is null)
        {
            _worker = new WorkerClient(_workerPath);
            _worker.OnEvent += doc =>
            {
                var root = doc.RootElement.Clone();
                var type = root.GetProperty("type").GetString();
                DispatcherQueue.TryEnqueue(() => HandleWorkerEvent(type, root));
            };
            if (_backupDir is not null)
            {
                OnScanClick(this, new RoutedEventArgs());
                if (_autoBackup) OnBackupClick(this, new RoutedEventArgs());
            }
        }
    }

    private void SetRunning(bool running, bool verifying = false)
    {
        _isRunning = running;
        _isVerifying = verifying;
        ProgressRow.Visibility = running ? Visibility.Visible : Visibility.Collapsed;
        BackupProgress.Value = 0;
        ProgressText.Text = "0%";
        BackupBtnLabel.Text = running ? "Pause" : "Backup";
        BackupBtnIcon.Glyph = running ? "\uE769" : "\uE768";
        UpdateEmptyState();
    }

    private void HandleWorkerEvent(string? type, JsonElement root)
    {
        if (type == "scan_complete")
        {
            _items.Clear();
            foreach (var it in root.GetProperty("items").EnumerateArray())
            {
                var remotePath = it.GetProperty("remote_path").GetString() ?? "";
                var name = it.GetProperty("file_name").GetString() ?? "";
                var ext = Path.GetExtension(name).TrimStart('.').ToUpperInvariant();
                var size = it.GetProperty("size").GetUInt64();
                var mtime = it.GetProperty("mtime_secs").GetInt64();
                var status = it.GetProperty("status").GetString() ?? "";
                string? destName = it.TryGetProperty("dest_name", out var dn) && dn.ValueKind == JsonValueKind.String
                    ? dn.GetString()
                    : null;
                _items.Add(new MediaItemView(remotePath, name, ext, size, mtime, status, destName));
            }
            _totalPendingBytes = root.TryGetProperty("total_pending_bytes", out var tpb) ? tpb.GetDouble() : 0;
            var freeStr = root.TryGetProperty("free_space_bytes", out var fsb) && fsb.ValueKind == JsonValueKind.Number
                ? $" • {fsb.GetDouble() / (1024 * 1024 * 1024):F1} GB free"
                : "";
            StatusText.Text = $"{root.GetProperty("total_files").GetInt32()} items • {root.GetProperty("pending_files").GetInt32()} pending{freeStr}";
            RefreshViews();
            RequestMissingThumbnails();
        }
        else if (type == "thumbnail_ready")
        {
            var rp = root.GetProperty("remote_path").GetString() ?? "";
            var tp = root.GetProperty("thumb_path").GetString();
            if (!string.IsNullOrEmpty(tp) && File.Exists(tp))
            {
                var item = _items.FirstOrDefault(i => i.RemotePath == rp);
                if (item is not null)
                {
                    item.ThumbImage = new BitmapImage(new Uri(tp));
                }
            }
        }
        else if (type == "file_progress")
        {
            var destName = root.GetProperty("dest_name").GetString() ?? "";
            var written = root.GetProperty("bytes_written").GetDouble();
            var total = root.GetProperty("total_bytes").GetDouble();
            if (_isVerifying && total > 0)
            {
                var pct = Math.Min(1.0, written / total);
                BackupProgress.Value = pct;
                ProgressText.Text = $"{(int)Math.Round(pct * 100)}%";
                StatusText.Text = $"Verifying {destName}...";
            }
            else
            {
                var done = _completedBytes + written;
                if (_totalPendingBytes > 0)
                {
                    var pct = Math.Min(1.0, done / _totalPendingBytes);
                    BackupProgress.Value = pct;
                    ProgressText.Text = $"{(int)Math.Round(pct * 100)}%";
                }
                var speedSuffix = "";
                var secs = _transferWatch.Elapsed.TotalSeconds;
                if (secs > 0.25 && done > 0)
                {
                    var bps = done / secs;
                    var mbps = bps / (1024 * 1024);
                    speedSuffix = _totalPendingBytes > done && bps > 0
                        ? $" • {mbps:F1} MB/s • ~{(long)((_totalPendingBytes - done) / bps)}s left"
                        : $" • {mbps:F1} MB/s";
                }
                StatusText.Text = $"Backing up {destName}{speedSuffix}";
            }
        }
        else if (type == "file_completed")
        {
            var rp = root.GetProperty("remote_path").GetString() ?? "";
            var dn = root.GetProperty("dest_name").GetString();
            var item = _items.FirstOrDefault(i => i.RemotePath == rp);
            if (item is not null)
            {
                _completedBytes += item.Size;
                item.Status = "backed_up";
                item.DestName = dn;
                TryLoadLocalThumbnail(item);
            }
        }
        else if (type == "deleted_from_disk")
        {
            var rp = root.GetProperty("remote_path").GetString() ?? "";
            _items.RemoveAll(i => i.RemotePath == rp);
            _selectedItem = null;
            InspectorSplit.IsPaneOpen = false;
            RefreshViews();
            OnScanClick(this, new RoutedEventArgs());
        }
        else if (type == "backup_complete" || type == "verify_complete" || type == "import_complete")
        {
            SetRunning(false);
            StatusBanner.Severity = InfoBarSeverity.Success;
            StatusBanner.Title = "Complete";
            StatusBanner.Message = $"Finished: {type}";
            StatusBanner.IsOpen = true;
            OnScanClick(this, new RoutedEventArgs());
        }
        else if (type == "error")
        {
            SetRunning(false);
            StatusBanner.Severity = InfoBarSeverity.Error;
            StatusBanner.Title = "Error";
            StatusBanner.Message = root.GetProperty("message").GetString() ?? "Unknown error";
            StatusBanner.IsOpen = true;
        }
    }

    private void TryLoadLocalThumbnail(MediaItemView item)
    {
        if (item.ThumbImage is not null || string.IsNullOrEmpty(_backupDir) || string.IsNullOrEmpty(item.DestName)) return;
        if (item.Name.EndsWith(".aae", StringComparison.OrdinalIgnoreCase)) return;
        var ext = Path.GetExtension(item.DestName).ToLowerInvariant();
        if (ext is ".mov" or ".mp4") return;
        var fullPath = Path.Combine(_backupDir, item.DestName);
        if (!File.Exists(fullPath)) return;
        try
        {
            var bmp = new BitmapImage { DecodePixelWidth = 256 };
            bmp.UriSource = new Uri(fullPath);
            item.ThumbImage = bmp;
        }
        catch { }
    }

    private void RequestMissingThumbnails()
    {
        if (_activeUdid is null) return;
        var batch = new List<object?[]>();
        foreach (var item in _filtered)
        {
            if (item.ThumbImage is not null) continue;
            // Load already backed-up local images directly without waiting on the worker loop.
            TryLoadLocalThumbnail(item);
            if (item.ThumbImage is not null) continue;
            if (_isRunning) continue;
            if (!_requestedThumbs.Add(item.RemotePath)) continue;
            batch.Add(new object?[] { item.RemotePath, item.Size, item.MtimeSecs, item.DestName });
            if (batch.Count >= 40)
            {
                _worker?.Send(new { type = "generate_thumbnails", udid = _activeUdid, backup_dir = _backupDir, items = batch });
                batch = new List<object?[]>();
            }
        }
        if (batch.Count > 0)
        {
            _worker?.Send(new { type = "generate_thumbnails", udid = _activeUdid, backup_dir = _backupDir, items = batch });
        }
    }

    private void RefreshViews()
    {
        if (FilterBox is null || PhotoGrid is null || PhotoTable is null) return;
        var filterIdx = FilterBox.SelectedIndex;
        var query = (SearchBox?.Text ?? "").Trim();
        _filtered = _items.Where(i =>
        {
            var isAae = i.Name.EndsWith(".aae", StringComparison.OrdinalIgnoreCase);
            var statusOk = filterIdx switch
            {
                1 => !isAae && i.Status == "pending",
                2 => !isAae && i.Status == "backed_up",
                3 => !isAae && i.Status == "archived",
                4 => isAae,
                _ => !isAae
            };
            if (!statusOk) return false;
            return string.IsNullOrEmpty(query) || i.Name.Contains(query, StringComparison.OrdinalIgnoreCase);
        }).ToList();

        PhotoGrid.ItemsSource = _filtered;
        PhotoTable.ItemsSource = _filtered;
        UpdateEmptyState();
    }

    private void UpdateEmptyState()
    {
        if (EmptyState is null) return;
        if (_activeUdid is null)
        {
            EmptyState.Visibility = Visibility.Visible;
            EmptyIcon.Glyph = "\uE8EA";
            EmptyTitle.Text = "No Device Selected";
            EmptyDesc.Text = "Plug in an iPhone or iPad via USB and tap Trust.";
            EmptyActionBtn.Visibility = Visibility.Collapsed;
            return;
        }
        if (string.IsNullOrEmpty(_backupDir))
        {
            EmptyState.Visibility = Visibility.Visible;
            EmptyIcon.Glyph = "\uE838";
            EmptyTitle.Text = $"Choose Backup Folder for {ActiveDeviceName()}";
            EmptyDesc.Text = "Each device is locked to its own folder with a portable SQLite index and BLAKE3 deduplication.";
            EmptyActionBtn.Visibility = Visibility.Visible;
            return;
        }
        EmptyActionBtn.Visibility = Visibility.Collapsed;
        if (_filtered.Count > 0)
        {
            EmptyState.Visibility = Visibility.Collapsed;
            return;
        }
        EmptyState.Visibility = Visibility.Visible;
        if (_isRunning && !_isVerifying)
        {
            EmptyIcon.Glyph = "\uE896";
            EmptyTitle.Text = "Backing Up Photos...";
            EmptyDesc.Text = "Photos are being streamed over USB and hashed with BLAKE3.";
        }
        else if (_items.Count == 0)
        {
            EmptyIcon.Glyph = "\uE8EA";
            EmptyTitle.Text = "Ready to Scan";
            EmptyDesc.Text = $"Click Scan to load photos from {ActiveDeviceName()}.";
        }
        else
        {
            EmptyIcon.Glyph = "\uE73E";
            EmptyTitle.Text = "All Caught Up";
            EmptyDesc.Text = "No items match this filter.";
        }
    }

    private void OnFilterChanged(object sender, SelectionChangedEventArgs e)
    {
        RefreshViews();
        RequestMissingThumbnails();
    }
    private void OnSearchChanged(object sender, TextChangedEventArgs e) => RefreshViews();

    private void OnFocusSearch(KeyboardAccelerator sender, KeyboardAcceleratorInvokedEventArgs args)
    {
        SearchBox.Focus(FocusState.Programmatic);
        args.Handled = true;
    }

    private void OnEscapePressed(KeyboardAccelerator sender, KeyboardAcceleratorInvokedEventArgs args)
    {
        if (InspectorSplit.IsPaneOpen)
        {
            ClearSelectionAndCloseInspector();
            args.Handled = true;
        }
    }

    private void OnCloseInspectorClick(object sender, RoutedEventArgs e) => ClearSelectionAndCloseInspector();

    private void ClearSelectionAndCloseInspector()
    {
        PhotoGrid.SelectedItem = null;
        PhotoGrid.SelectedItems.Clear();
        PhotoTable.SelectedItem = null;
        PhotoTable.SelectedItems.Clear();
        _selectedItem = null;
        BackupSelectedBtn.Visibility = Visibility.Collapsed;
        InspectorSplit.IsPaneOpen = false;
    }

    private void OnPhotoSelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        var listControl = LayoutToggle.IsChecked == true ? (ListViewBase)PhotoTable : PhotoGrid;
        var count = listControl.SelectedItems.Count;
        BackupSelectedBtn.Visibility = count > 0 && !_isRunning && !string.IsNullOrEmpty(_backupDir) ? Visibility.Visible : Visibility.Collapsed;
        if (count > 0) BackupSelectedBtn.Content = $"Back Up Selected ({count})";

        var idx = listControl.SelectedIndex;
        if (idx >= 0 && idx < _filtered.Count)
        {
            _selectedItem = _filtered[idx];
            InspName.Text = _selectedItem.Name;
            InspMeta.Text = $"{_selectedItem.Type} • {_selectedItem.SizeLabel} • {_selectedItem.StatusLabel}";
            if (_backupDir is not null && _selectedItem.DestName is { Length: > 0 } dest)
            {
                var fullPath = Path.Combine(_backupDir, dest);
                if (File.Exists(fullPath))
                {
                    var fullBmp = new BitmapImage { DecodePixelWidth = 520 };
                    fullBmp.UriSource = new Uri(fullPath);
                    InspImage.Source = fullBmp;
                    InspImage.Visibility = Visibility.Visible;
                }
                else
                {
                    InspImage.Source = _selectedItem.ThumbImage;
                    InspImage.Visibility = _selectedItem.ThumbImage is null ? Visibility.Collapsed : Visibility.Visible;
                }
            }
            else
            {
                InspImage.Source = _selectedItem.ThumbImage;
                InspImage.Visibility = _selectedItem.ThumbImage is null ? Visibility.Collapsed : Visibility.Visible;
            }
            InspectorSplit.IsPaneOpen = true;
        }
        else
        {
            _selectedItem = null;
            InspectorSplit.IsPaneOpen = false;
        }
    }

    private void OnLayoutToggle(object sender, RoutedEventArgs e)
    {
        var isTable = LayoutToggle.IsChecked == true;
        var hasFolder = !string.IsNullOrEmpty(_backupDir);
        PhotoGrid.Visibility = hasFolder && !isTable ? Visibility.Visible : Visibility.Collapsed;
        PhotoTable.Visibility = hasFolder && isTable ? Visibility.Visible : Visibility.Collapsed;
        LayoutToggleIcon.Glyph = isTable ? "\uE80A" : "\uE8FD";
    }

    private void OnRevealClick(object sender, RoutedEventArgs e)
    {
        if (_backupDir is not null && _selectedItem?.DestName is { Length: > 0 } dest)
        {
            var path = Path.Combine(_backupDir, dest);
            if (File.Exists(path)) Process.Start("explorer.exe", $"/select,\"{path}\"");
        }
    }

    private async void OnDeleteClick(object sender, RoutedEventArgs e)
    {
        if (_selectedItem?.DestName is not { Length: > 0 } dest || _activeUdid is null || _backupDir is null) return;
        var confirm = new ContentDialog
        {
            Title = "Delete from Disk?",
            Content = $"Remove {_selectedItem.Name} from the backup folder? The file on iPhone stays untouched.",
            PrimaryButtonText = "Delete",
            CloseButtonText = "Cancel",
            DefaultButton = ContentDialogButton.Close,
            XamlRoot = Content.XamlRoot
        };
        if (await confirm.ShowAsync() == ContentDialogResult.Primary)
        {
            _worker?.Send(new
            {
                type = "delete_from_disk",
                udid = _activeUdid,
                backup_dir = _backupDir,
                remote_path = _selectedItem.RemotePath,
                dest_name = dest,
                remove_orphan_aae = _pruneOrphanAae
            });
        }
    }

    private Task<(bool ok, string? error)> TryLockFolderAsync(string dir, string udid)
    {
        return Task.Run(() =>
        {
            var ok = TryLockFolder(dir, udid, out var err);
            return (ok, err);
        });
    }

    private bool TryLockFolder(string dir, string udid, out string? error)
    {
        error = null;
        try
        {
            using var proc = Process.Start(new ProcessStartInfo
            {
                FileName = _workerPath,
                Arguments = $"--lock-folder \"{dir}\" \"{udid}\"",
                UseShellExecute = false,
                RedirectStandardError = true,
                StandardErrorEncoding = System.Text.Encoding.UTF8,
                CreateNoWindow = true,
            });
            if (proc is null) return false;
            var err = proc.StandardError.ReadToEnd().Trim();
            proc.WaitForExit();
            if (proc.ExitCode == 0) return true;
            error = string.IsNullOrEmpty(err) ? "Folder is locked to another iPhone." : err;
            return false;
        }
        catch (Exception ex) { error = ex.Message; return false; }
    }

    private async void OnNavItemInvoked(NavigationView sender, NavigationViewItemInvokedEventArgs args)
    {
        if (args.IsSettingsInvoked)
        {
            var autoSw = new ToggleSwitch { Header = "Auto-Backup on USB Connect", IsOn = _autoBackup };
            var vidSw = new ToggleSwitch { Header = "Include Videos (.MOV / .MP4)", IsOn = _includeVideos };
            var aaeSw = new ToggleSwitch { Header = "Include .AAE Edit Sidecars", IsOn = _includeAae };
            var pruneSw = new ToggleSwitch { Header = "Auto-Prune Orphan .AAE Files", IsOn = _pruneOrphanAae };
            var dateSw = new ToggleSwitch { Header = "Prefix Filenames with Date (YYYY-MM-DD_)", IsOn = _datePrefix };
            var folderBtn = new Button { Content = string.IsNullOrEmpty(_backupDir) ? "Choose Locked Folder..." : _backupDir };
            folderBtn.Click += async (_, _) =>
            {
                if (_activeUdid is null) return;
                var picker = new FolderPicker();
                picker.FileTypeFilter.Add("*");
                InitializeWithWindow.Initialize(picker, WindowNative.GetWindowHandle(this));
                var folder = await picker.PickSingleFolderAsync();
                if (folder is not null)
                {
                    var (ok, err) = await TryLockFolderAsync(folder.Path, _activeUdid);
                    if (ok)
                    {
                        _backupDir = folder.Path;
                        folderBtn.Content = _backupDir;
                        SaveConfigs();
                    }
                    else
                    {
                        StatusBanner.Severity = InfoBarSeverity.Error;
                        StatusBanner.Title = "Folder Lock Error";
                        StatusBanner.Message = err ?? "Cannot lock folder";
                        StatusBanner.IsOpen = true;
                    }
                }
            };
            var tipBanner = new InfoBar
            {
                IsOpen = true,
                IsClosable = false,
                Severity = InfoBarSeverity.Informational,
                Title = "iPhone Raw Transfer Tip",
                Message = "On iPhone, open Settings -> Apps -> Photos -> Transfer to Mac or PC -> Keep Originals to avoid on-device JPEG conversion."
            };
            var aboutRow = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 12, Margin = new Thickness(0, 6, 0, 0) };
            var iconPath = Path.Combine(AppContext.BaseDirectory, "Assets", "icon.svg");
            if (File.Exists(iconPath))
            {
                aboutRow.Children.Add(new Image { Source = new SvgImageSource(new Uri(iconPath)), Width = 48, Height = 48 });
            }
            var aboutText = new StackPanel { VerticalAlignment = VerticalAlignment.Center };
            aboutText.Children.Add(new TextBlock { Text = "Universal PhotoBackup", Style = Application.Current.Resources["BodyStrongTextBlockStyle"] as Style });
            aboutText.Children.Add(new TextBlock { Text = "Version 0.1.5 • Rust + idevice AFC + BLAKE3", Style = Application.Current.Resources["CaptionTextBlockStyle"] as Style });
            aboutRow.Children.Add(aboutText);

            var panel = new StackPanel { Spacing = 8 };
            panel.Children.Add(folderBtn);
            panel.Children.Add(autoSw);
            panel.Children.Add(vidSw);
            panel.Children.Add(aaeSw);
            panel.Children.Add(pruneSw);
            panel.Children.Add(dateSw);
            panel.Children.Add(tipBanner);
            panel.Children.Add(aboutRow);

            var dlg = new ContentDialog { Title = "Settings", Content = panel, CloseButtonText = "Done", XamlRoot = Content.XamlRoot };
            await dlg.ShowAsync();
            _autoBackup = autoSw.IsOn;
            _includeVideos = vidSw.IsOn;
            _includeAae = aaeSw.IsOn;
            _pruneOrphanAae = pruneSw.IsOn;
            _datePrefix = dateSw.IsOn;
            SaveConfigs();
            OnScanClick(this, new RoutedEventArgs());
        }
        else if (args.InvokedItemContainer?.Tag is string udid)
        {
            _activeUdid = udid;
            var dev = _devices.FirstOrDefault(d => d.udid == udid);
            if (dev is not null) Title = $"{dev.name} - Universal PhotoBackup";
            ApplyConfig(udid);
            OnScanClick(this, new RoutedEventArgs());
        }
    }

    private void OnScanClick(object sender, RoutedEventArgs e)
    {
        if (_activeUdid is null || _backupDir is null) return;
        _worker?.Send(new { type = "scan", udid = _activeUdid, backup_dir = _backupDir, include_videos = _includeVideos, include_aae = _includeAae });
    }

    private void OnBackupSelectedClick(object sender, RoutedEventArgs e)
    {
        var listControl = LayoutToggle.IsChecked == true ? (ListViewBase)PhotoTable : PhotoGrid;
        var selected = listControl.SelectedItems.OfType<MediaItemView>().Select(i => i.RemotePath).ToArray();
        if (_activeUdid is null || _backupDir is null || selected.Length == 0) return;
        _completedBytes = 0;
        _transferWatch.Restart();
        SetRunning(true, verifying: false);
        _worker?.Send(new
        {
            type = "start_backup",
            udid = _activeUdid,
            backup_dir = _backupDir,
            include_videos = _includeVideos,
            include_aae = _includeAae,
            only_remote_paths = selected,
            date_prefix = _datePrefix
        });
    }

    private void OnBackupClick(object sender, RoutedEventArgs e)
    {
        if (_isRunning)
        {
            _worker?.Send(new { type = "cancel" });
            SetRunning(false);
            StatusText.Text = "Paused";
            return;
        }
        if (_activeUdid is null || _backupDir is null) return;
        _completedBytes = 0;
        _transferWatch.Restart();
        SetRunning(true, verifying: false);
        _worker?.Send(new { type = "start_backup", udid = _activeUdid, backup_dir = _backupDir, include_videos = _includeVideos, include_aae = _includeAae, date_prefix = _datePrefix });
    }

    private void OnVerifyClick(object sender, RoutedEventArgs e)
    {
        if (_activeUdid is null || _backupDir is null) return;
        _transferWatch.Restart();
        SetRunning(true, verifying: true);
        _worker?.Send(new { type = "verify_backup", udid = _activeUdid, backup_dir = _backupDir, prune_orphan_aae = _pruneOrphanAae });
    }

    private async void OnImportClick(object sender, RoutedEventArgs e)
    {
        if (_activeUdid is null || _backupDir is null) return;
        var picker = new FolderPicker();
        picker.FileTypeFilter.Add("*");
        InitializeWithWindow.Initialize(picker, WindowNative.GetWindowHandle(this));
        var folder = await picker.PickSingleFolderAsync();
        if (folder is null) return;
        _transferWatch.Restart();
        SetRunning(true, verifying: false);
        _worker?.Send(new { type = "import_folder", udid = _activeUdid, backup_dir = _backupDir, source_dir = folder.Path, include_videos = _includeVideos, include_aae = _includeAae, date_prefix = _datePrefix });
    }
}
