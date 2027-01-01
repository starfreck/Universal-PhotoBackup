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

namespace UniversalPhotoBackup;

public sealed class MediaItemView : INotifyPropertyChanged
{
    private ImageSource? _thumbImage;
    private string _status;
    private string? _destName;
    private string? _location;

    public MediaItemView(string remotePath, string name, string type, ulong size, long mtimeSecs, string status, string? destName, string? location = null)
    {
        RemotePath = remotePath;
        Name = name;
        Type = type;
        Size = size;
        MtimeSecs = mtimeSecs;
        _status = status;
        _destName = destName;
        _location = location;
    }

    public string RemotePath { get; }
    public string Name { get; }
    public string Type { get; }
    public ulong Size { get; }
    public long MtimeSecs { get; }
    public string? Location => _location;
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

public sealed class PersonCardView : INotifyPropertyChanged
{
    private ImageSource? _avatarImage;

    public PersonCardView(long clusterId, string name, int photoCount, string? coverDest, float coverX, float coverY, float coverW, float coverH)
    {
        ClusterId = clusterId;
        Name = name;
        PhotoCount = photoCount;
        CoverDest = coverDest;
        CoverX = coverX;
        CoverY = coverY;
        CoverW = coverW;
        CoverH = coverH;
    }

    public long ClusterId { get; }
    public string Name { get; set; }
    public int PhotoCount { get; set; }
    public string? CoverDest { get; }
    public float CoverX { get; }
    public float CoverY { get; }
    public float CoverW { get; }
    public float CoverH { get; }
    public string DisplayName => string.IsNullOrWhiteSpace(Name) ? $"Person #{ClusterId}" : Name;
    public string CountLabel => $"{PhotoCount} photos";

    public ImageSource? AvatarImage
    {
        get => _avatarImage;
        set { _avatarImage = value; OnPropertyChanged(); }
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
    public bool organize_by_month { get; set; }
    public string? device_name { get; set; }
    public string? device_class { get; set; }
    public string? platform { get; set; }
}

public sealed partial class MainWindow : Window
{
    private readonly string _workerPath;
    private readonly string _configPath;
    private readonly string _prefsPath;
    private Dictionary<string, DeviceConfigModel> _configs = new();
    private List<ConnectedDevice> _devices = new();
    private WorkerClient? _worker;
    private readonly DispatcherQueueTimer _pollTimer;
    private string? _activeUdid;
    private string? _backupDir;
    private bool _isRunning;
    private bool _isVerifying;
    private bool _isImporting;
    private bool _isCancelling;
    private bool _isPaused;
    private bool _isDriveDisconnected;
    private double _completedBytes;
    private double _totalPendingBytes;
    private readonly Stopwatch _transferWatch = new();
    private bool _autoBackup;
    private bool _includeVideos = true;
    private bool _includeAae;
    private bool _pruneOrphanAae = true;
    private bool _datePrefix;
    private bool _organizeByMonth;
    private bool _allowWifi;
    private bool _aiEnabled;
    private bool _aiPromptDismissed;
    private bool _aiFacesEnabled = true;
    private bool _aiVideosEnabled = true;
    private string _aiPackId = "light";
    private string? _aiDbPackId;
    private bool _aiLightReady;
    private bool _aiAccurateReady;
    private bool _aiUltraReady;
    private ulong _aiLightBytes;
    private ulong _aiAccurateBytes;
    private ulong _aiUltraBytes;
    private bool _aiReady;
    private ulong _aiModelsBytes;
    private bool _aiDownloading;
    private double _aiDownloadProgress;
    private string _aiDownloadDetail = "";
    private int _aiIndexedCount;
    private int _aiTotalCount;
    private int _aiVideoIndexedCount;
    private int _aiVideoTotalCount;
    private int _aiPeopleCount;
    private int _aiIndexDone;
    private int _aiIndexTotal;
    private ulong _aiDbBytes;
    private bool _aiIndexing;
    private bool _aiUnindexedDismissed;
    private string? _aiNoticeMessage;
    private string _aiSearchQuery = "";
    private readonly Dictionary<string, double> _aiSearchScores = new();
    private readonly List<PersonCardView> _aiPeople = new();
    private readonly Dictionary<long, string> _avatarPaths = new();
    private string _activeSection = "photos";
    private long? _selectedPersonClusterId;
    private long? _loadingPersonClusterId;
    private readonly HashSet<string> _personFilterPaths = new();
    private readonly Dictionary<long, HashSet<string>> _personPathsCache = new();
    private readonly List<(string Name, int Count)> _places = new();
    private string? _selectedPlace;
    private bool _didRescanForPlaces;
    private string _sortMode = "newest";
    private readonly List<int> _years = new();
    private bool _updateChecking;
    private bool _updateAvailable;
    private string _updateLatestVersion = "";
    private string _updateReleaseNotes = "";
    private string _updateAssetName = "";
    private string _updateAssetUrl = "";
    private string _updatePackageType = "";
    private string _updatePackageLabel = "";
    private bool _updateDownloading;
    private double _updateProgress;
    private string _updateStatusText = "";
    private Action? _updateRefreshUi;

    private static string CurrentAppVersion()
    {
        var v = typeof(MainWindow).Assembly.GetName().Version;
        return v is not null ? $"{v.Major}.{v.Minor}.{v.Build}" : "0.5.1";
    }
    private DispatcherQueueTimer? _aiSearchTimer;
    private Action? _aiSettingsRefreshUi;
    private ulong _dedupSavedBytes;
    private ulong _dedupSavedCount;
    private long? _lastBackupAt;
    private readonly List<MediaItemView> _items = new();
    private List<MediaItemView> _filtered = new();
    private readonly HashSet<string> _requestedThumbs = new();
    private readonly HashSet<string> _lastRunFailedPaths = new();
    private MediaItemView? _selectedItem;

    public MainWindow()
    {
        InitializeComponent();
        Title = "Universal PhotoBackup";
        StatusBanner.RegisterPropertyChangedCallback(InfoBar.SeverityProperty, (_, _) =>
        {
            if (StatusBannerCopyBtn is not null)
            {
                StatusBannerCopyBtn.Visibility = (StatusBanner.Severity is InfoBarSeverity.Error or InfoBarSeverity.Warning)
                    ? Visibility.Visible
                    : Visibility.Collapsed;
            }
        });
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
        _prefsPath = Path.Combine(cfgDir, "prefs.json");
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
        try
        {
            if (File.Exists(_prefsPath))
            {
                using var doc = JsonDocument.Parse(File.ReadAllText(_prefsPath));
                if (doc.RootElement.TryGetProperty("allow_wifi", out var w)) _allowWifi = w.GetBoolean();
                if (doc.RootElement.TryGetProperty("ai_enabled", out var ai)) _aiEnabled = ai.GetBoolean();
                if (doc.RootElement.TryGetProperty("ai_prompt_dismissed", out var pd)) _aiPromptDismissed = pd.GetBoolean();
                if (doc.RootElement.TryGetProperty("ai_faces_enabled", out var af)) _aiFacesEnabled = af.GetBoolean();
                if (doc.RootElement.TryGetProperty("ai_videos_enabled", out var av)) _aiVideosEnabled = av.GetBoolean();
                if (doc.RootElement.TryGetProperty("ai_pack_id", out var ap) && ap.GetString() is string pid)
                    _aiPackId = pid is "accurate" or "ultra" ? pid : "light";
            }
        }
        catch { }
    }

    private void EnsureWorkerStarted()
    {
        if (_worker is not null) return;
        _worker = new WorkerClient(_workerPath);
        _worker.OnEvent += doc =>
        {
            var root = doc.RootElement.Clone();
            var type = root.GetProperty("type").GetString();
            DispatcherQueue.TryEnqueue(() => HandleWorkerEvent(type, root));
        };
    }

    private void SaveConfigs()
    {
        if (_activeUdid is not null)
        {
            var dev = _devices.FirstOrDefault(d => d.udid == _activeUdid);
            _configs[_activeUdid] = new DeviceConfigModel
            {
                backup_dir = _backupDir ?? "",
                auto_backup = _autoBackup,
                include_videos = _includeVideos,
                include_aae = _includeAae,
                prune_orphan_aae = _pruneOrphanAae,
                date_prefix = _datePrefix,
                organize_by_month = _organizeByMonth,
                device_name = dev?.name,
                device_class = dev?.device_class,
                platform = dev?.platform,
            };
        }
        try { File.WriteAllText(_configPath, JsonSerializer.Serialize(_configs)); } catch { }
        try { File.WriteAllText(_prefsPath, JsonSerializer.Serialize(new { allow_wifi = _allowWifi, ai_enabled = _aiEnabled, ai_prompt_dismissed = _aiPromptDismissed, ai_faces_enabled = _aiFacesEnabled, ai_videos_enabled = _aiVideosEnabled, ai_pack_id = _aiPackId })); } catch { }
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
            _organizeByMonth = cfg.organize_by_month;
        }
        else
        {
            _backupDir = null;
            _autoBackup = false;
            _includeVideos = true;
            _includeAae = false;
            _pruneOrphanAae = true;
            _datePrefix = false;
            _organizeByMonth = false;
        }
        _places.Clear();
        _selectedPlace = null;
        _didRescanForPlaces = false;
        RefreshPlacesBox();
        UpdateFolderGateUI();
    }

    private bool IsOffline() =>
        string.Equals(_devices.FirstOrDefault(d => d.udid == _activeUdid)?.connection, "offline", StringComparison.OrdinalIgnoreCase);

    private string ActiveDeviceName() =>
        _devices.FirstOrDefault(d => d.udid == _activeUdid)?.name ?? "Universal PhotoBackup";

    private bool IsActiveAndroid() =>
        _devices.FirstOrDefault(d => d.udid == _activeUdid)?.IsAndroid == true;

    private void UpdateFolderGateUI()
    {
        if (ImportBtn is null || EmptyState is null) return;
        var hasDevice = _activeUdid is not null;
        var hasFolder = hasDevice && !string.IsNullOrEmpty(_backupDir);
        var offline = IsOffline();
        var isAndroid = IsActiveAndroid();

        DeviceHeaderTitle.Text = hasDevice ? ActiveDeviceName() : "Universal PhotoBackup";
        DeviceHeaderSubtitle.Text = hasFolder
            ? (offline ? $"{_backupDir} (Offline)" : _backupDir!)
            : (hasDevice ? "Choose a locked backup folder to get started" : "Select a saved backup folder or connect an iPhone, iPad, or Android phone");
        TitleSubtitle.Text = hasFolder ? $"- {Path.GetFileName(_backupDir)}" : "";

        if (AaeFilterItem is not null)
        {
            AaeFilterItem.Visibility = isAndroid ? Visibility.Collapsed : Visibility.Visible;
        }
        if (isAndroid && FilterBox is not null && FilterBox.SelectedIndex == 5)
        {
            FilterBox.SelectedIndex = 0;
        }

        ImportBtn.IsEnabled = hasFolder && !_isDriveDisconnected;
        VerifyBtn.IsEnabled = hasFolder && !_isDriveDisconnected;
        ScanBtn.IsEnabled = hasFolder;
        BackupBtn.IsEnabled = hasFolder && !offline && !_isCancelling && !_isDriveDisconnected;
        MoreBtn.IsEnabled = hasFolder;
        if (FreePhoneMenuItem is not null) FreePhoneMenuItem.IsEnabled = hasFolder && !offline;
        if (!hasFolder || offline)
        {
            BackupSelectedBtn.Visibility = Visibility.Collapsed;
            RetryFailedBtn.Visibility = Visibility.Collapsed;
        }
        var inPersonDetail = _activeSection == "people" && _selectedPersonClusterId is not null;
        var inPeopleGrid = _activeSection == "people" && _selectedPersonClusterId is null;
        if (FilterBar is not null) FilterBar.Visibility = hasFolder ? Visibility.Visible : Visibility.Collapsed;
        if (FilterBox is not null) FilterBox.Visibility = hasFolder && _activeSection == "photos" ? Visibility.Visible : Visibility.Collapsed;
        if (LayoutToggle is not null) LayoutToggle.Visibility = hasFolder && !inPeopleGrid ? Visibility.Visible : Visibility.Collapsed;
        if (PeoplePanel is not null) PeoplePanel.Visibility = hasFolder && inPeopleGrid ? Visibility.Visible : Visibility.Collapsed;
        if (PhotoGrid is not null) PhotoGrid.Visibility = hasFolder && !inPeopleGrid && LayoutToggle?.IsChecked != true ? Visibility.Visible : Visibility.Collapsed;
        if (PhotoTable is not null) PhotoTable.Visibility = hasFolder && !inPeopleGrid && LayoutToggle?.IsChecked == true ? Visibility.Visible : Visibility.Collapsed;
        RefreshPeopleBar();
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
        var allowWifi = _allowWifi;
        var liveList = await Task.Run(() => WorkerClient.ListDevices(_workerPath, allowWifi));
        bool cfgDirty = false;
        foreach (var d in liveList)
        {
            if (_configs.TryGetValue(d.udid, out var c)
                && (c.device_name != d.name || c.device_class != d.device_class || c.platform != d.platform))
            {
                c.device_name = d.name;
                c.device_class = d.device_class;
                c.platform = d.platform;
                cfgDirty = true;
            }
        }
        if (cfgDirty) { try { File.WriteAllText(_configPath, JsonSerializer.Serialize(_configs)); } catch { } }

        var liveIds = liveList.Select(d => d.udid).ToHashSet();
        var merged = new List<ConnectedDevice>(liveList);
        foreach (var kv in _configs)
        {
            if (!string.IsNullOrEmpty(kv.Value.backup_dir) && !liveIds.Contains(kv.Key))
            {
                var isAnd = string.Equals(kv.Value.platform, "android", StringComparison.OrdinalIgnoreCase)
                    || kv.Key.StartsWith("android:", StringComparison.Ordinal);
                merged.Add(new ConnectedDevice
                {
                    udid = kv.Key,
                    device_id = 0,
                    name = string.IsNullOrEmpty(kv.Value.device_name) ? Path.GetFileName(kv.Value.backup_dir) : kv.Value.device_name!,
                    device_class = string.IsNullOrEmpty(kv.Value.device_class) ? (isAnd ? "Android" : "iPhone") : kv.Value.device_class!,
                    connection = "offline",
                    platform = string.IsNullOrEmpty(kv.Value.platform) ? (isAnd ? "android" : "ios") : kv.Value.platform!,
                });
            }
        }

        ApplyDeviceListToNav(merged);
        if (_activeUdid is not null && _worker is null)
        {
            EnsureWorkerStarted();
            if (_backupDir is not null)
            {
                OnScanClick(this, new RoutedEventArgs());
                if (_autoBackup && !IsOffline()) OnBackupClick(this, new RoutedEventArgs());
            }
        }
        else if (_isDriveDisconnected && !string.IsNullOrEmpty(_backupDir) && Directory.Exists(_backupDir))
        {
            OnScanClick(this, new RoutedEventArgs());
        }
    }

    private void ApplyDeviceListToNav(List<ConnectedDevice> merged, bool forceRefresh = false)
    {
        if (!forceRefresh && merged.Select(d => d.udid + ":" + d.connection).SequenceEqual(_devices.Select(d => d.udid + ":" + d.connection))) return;

        var wasOffline = IsOffline();
        _devices = merged;
        NavView.MenuItems.Clear();
        foreach (var dev in _devices)
        {
            var glyph = string.Equals(dev.device_class, "iPad", StringComparison.OrdinalIgnoreCase)
                ? "\uE70A"
                : "\uE8EA";
            var subText = dev.connection switch
            {
                "wifi" => "Wi-Fi",
                "offline" => "Offline",
                _ => "USB"
            };
            if (_configs.TryGetValue(dev.udid, out var dcfg) && !string.IsNullOrEmpty(dcfg.backup_dir))
            {
                subText += $" • {Path.GetFileName(dcfg.backup_dir)}";
            }
            var rowPanel = new StackPanel { Spacing = 1, Padding = new Thickness(0, 2, 0, 2) };
            rowPanel.Children.Add(new TextBlock
            {
                Text = dev.name,
                TextWrapping = TextWrapping.Wrap,
                MaxLines = 2,
                TextTrimming = TextTrimming.CharacterEllipsis,
            });
            rowPanel.Children.Add(new TextBlock
            {
                Text = subText,
                FontSize = 11,
                Opacity = 0.7,
                TextTrimming = TextTrimming.CharacterEllipsis,
            });
            var navItem = new NavigationViewItem
            {
                Content = rowPanel,
                Icon = new FontIcon { Glyph = glyph },
                Tag = dev.udid,
            };
            ToolTipService.SetToolTip(navItem, dev.name);
            if (_configs.ContainsKey(dev.udid))
            {
                var removeMi = new MenuFlyoutItem { Text = "Remove Backup Folder from List" };
                var targetUdid = dev.udid;
                removeMi.Click += async (_, _) => await ConfirmAndRemoveBackupFolderAsync(targetUdid);
                var fly = new MenuFlyout();
                fly.Items.Add(removeMi);
                navItem.ContextFlyout = fly;
            }
            NavView.MenuItems.Add(navItem);
        }
        if (_activeUdid is null && _devices.Count > 0)
        {
            _activeUdid = _devices[0].udid;
            Title = $"{_devices[0].name} - Universal PhotoBackup";
            ApplyConfig(_activeUdid);
        }
        else if (_activeUdid is not null && !forceRefresh && wasOffline != IsOffline())
        {
            UpdateFolderGateUI();
            if (!IsOffline() && _backupDir is not null) OnScanClick(this, new RoutedEventArgs());
        }
    }

    private void SetRunning(bool running, bool verifying = false, bool importing = false)
    {
        _isRunning = running;
        _isVerifying = verifying;
        _isImporting = importing;
        if (!running) _isCancelling = false;
        ProgressRow.Visibility = running ? Visibility.Visible : Visibility.Collapsed;
        BackupProgress.Value = 0;
        ProgressText.Text = "0%";
        BackupBtn.IsEnabled = !string.IsNullOrEmpty(_backupDir) && !_isCancelling;
        BackupBtnLabel.Text = _isCancelling ? "Pausing..." : (running ? "Pause" : (_isPaused ? "Resume" : "Backup"));
        BackupBtnIcon.Glyph = running ? "\uE769" : "\uE768";
        UpdateRetryFailedButton();
        UpdateEmptyState();
    }

    private void HandleWorkerEvent(string? type, JsonElement root)
    {
        if (type == "scan_complete")
        {
            _isDriveDisconnected = false;
            _items.Clear();
            foreach (var it in root.GetProperty("items").EnumerateArray())
            {
                var remotePath = it.GetProperty("remote_path").GetString() ?? "";
                var name = it.GetProperty("file_name").GetString() ?? "";
                var ext = Path.GetExtension(name).TrimStart('.').ToUpperInvariant();
                var size = it.GetProperty("size").GetUInt64();
                var mtime = it.GetProperty("mtime_secs").GetInt64();
                var status = it.GetProperty("status").GetString() ?? "";
                if (status == "pending" && _lastRunFailedPaths.Contains(remotePath)) status = "failed";
                string? destName = it.TryGetProperty("dest_name", out var dn) && dn.ValueKind == JsonValueKind.String
                    ? dn.GetString()
                    : null;
                string? loc = it.TryGetProperty("location", out var lc) && lc.ValueKind == JsonValueKind.String
                    ? lc.GetString()
                    : null;
                _items.Add(new MediaItemView(remotePath, name, ext, size, mtime, status, destName, loc));
            }
            _totalPendingBytes = root.TryGetProperty("total_pending_bytes", out var tpb) ? tpb.GetDouble() : 0;
            _dedupSavedBytes = root.TryGetProperty("dedup_saved_bytes", out var dsb) ? dsb.GetUInt64() : 0;
            _dedupSavedCount = root.TryGetProperty("dedup_saved_count", out var dsc) ? dsc.GetUInt64() : 0;
            _lastBackupAt = root.TryGetProperty("last_backup_at", out var lba) && lba.ValueKind == JsonValueKind.Number
                ? lba.GetInt64()
                : null;
            DedupSummaryText.Text = _dedupSavedBytes > 0
                ? $"Saved {_dedupSavedBytes / (1024.0 * 1024.0):F1} MB via BLAKE3 ({_dedupSavedCount} skipped)"
                : "";
            var freeStr = root.TryGetProperty("free_space_bytes", out var fsb) && fsb.ValueKind == JsonValueKind.Number
                ? $" • {fsb.GetDouble() / (1024 * 1024 * 1024):F1} GB free"
                : "";
            StatusText.Text = $"{root.GetProperty("total_files").GetInt32()} items • {root.GetProperty("pending_files").GetInt32()} pending{freeStr}";
            UpdateRetryFailedButton();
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
        else if (type == "stage_progress")
        {
            if (_isCancelling) return;
            var stage = root.TryGetProperty("stage", out var se) ? (se.GetString() ?? "Working") : "Working";
            var detail = root.TryGetProperty("detail", out var de) ? (de.GetString() ?? "") : "";
            if (root.TryGetProperty("progress", out var pe) && pe.ValueKind == JsonValueKind.Number)
            {
                var pct = Math.Min(1.0, Math.Max(BackupProgress.Value, pe.GetDouble()));
                BackupProgress.Value = pct;
                ProgressText.Text = $"{(int)Math.Round(pct * 100)}%";
            }
            if (!string.IsNullOrEmpty(detail))
            {
                StatusText.Text = detail;
                if (_isImporting)
                {
                    StatusBanner.Severity = InfoBarSeverity.Informational;
                    StatusBanner.Title = stage;
                    StatusBanner.Message = detail;
                    StatusBanner.IsOpen = true;
                }
            }
        }
        else if (type == "file_progress")
        {
            if (_isCancelling) return;
            var destName = root.GetProperty("dest_name").GetString() ?? "";
            var rp = root.TryGetProperty("remote_path", out var rpe) ? (rpe.GetString() ?? "") : "";
            var written = root.GetProperty("bytes_written").GetDouble();
            var total = root.GetProperty("total_bytes").GetDouble();
            if (_isVerifying && total > 0)
            {
                var pct = Math.Min(1.0, written / total);
                BackupProgress.Value = pct;
                ProgressText.Text = $"{(int)Math.Round(pct * 100)}%";
                StatusText.Text = $"Verifying {destName}...";
            }
            else if (_isImporting && total > 0)
            {
                var pct = Math.Max(BackupProgress.Value, Math.Min(1.0, written / total));
                BackupProgress.Value = pct;
                ProgressText.Text = $"{(int)Math.Round(pct * 100)}%";
                var verb = rp.StartsWith("imported-zip://", StringComparison.Ordinal) ? "Unzipping" : "Importing";
                var msg = $"{verb} {destName}...";
                StatusText.Text = msg;
                StatusBanner.Severity = InfoBarSeverity.Informational;
                StatusBanner.Title = verb;
                StatusBanner.Message = msg;
                StatusBanner.IsOpen = true;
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
                _lastRunFailedPaths.Remove(rp);
                _completedBytes += item.Size;
                item.Status = "backed_up";
                item.DestName = dn;
                TryLoadLocalThumbnail(item);
            }
        }
        else if (type == "file_failed")
        {
            var rp = root.GetProperty("remote_path").GetString() ?? "";
            _lastRunFailedPaths.Add(rp);
            var item = _items.FirstOrDefault(i => i.RemotePath == rp);
            if (item is not null) item.Status = "failed";
            UpdateRetryFailedButton();
        }
        else if (type == "deleted_from_device")
        {
            SetRunning(false);
            var del = root.GetProperty("deleted_count").GetInt32();
            var fail = root.GetProperty("failed_count").GetInt32();
            var freedMb = root.GetProperty("freed_bytes").GetDouble() / (1024 * 1024);
            StatusBanner.Severity = InfoBarSeverity.Success;
            StatusBanner.Title = "Freed Phone Space";
            StatusBanner.Message = $"Removed {del} verified originals ({freedMb:F1} MB freed, {fail} skipped). Local backups untouched.";
            StatusBanner.IsOpen = true;
            OnScanClick(this, new RoutedEventArgs());
        }
        else if (type == "layout_migrated")
        {
            SetRunning(false);
            var moved = root.GetProperty("moved_count").GetInt32();
            StatusBanner.Severity = InfoBarSeverity.Success;
            StatusBanner.Title = "Layout Updated";
            StatusBanner.Message = $"Safely organized {moved} existing files.";
            StatusBanner.IsOpen = true;
            OnScanClick(this, new RoutedEventArgs());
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
            var cancelled = root.TryGetProperty("cancelled", out var ce) && ce.GetBoolean();
            _isPaused = cancelled && type == "backup_complete";
            SetRunning(false);
            if (cancelled)
            {
                if (type == "import_complete")
                {
                    var imp = root.TryGetProperty("imported_count", out var ie) ? ie.GetInt32() : 0;
                    var del = root.TryGetProperty("deleted_source_count", out var de) ? de.GetInt32() : 0;
                    StatusText.Text = del > 0 ? $"Import paused ({imp} imported, {del} deleted from source)" : $"Import paused ({imp} imported)";
                }
                else
                {
                    StatusText.Text = "Paused";
                }
            }
            else
            {
                if (type == "import_complete")
                {
                    var imp = root.TryGetProperty("imported_count", out var ie) ? ie.GetInt32() : 0;
                    var dup = root.TryGetProperty("deduped_count", out var dupe) ? dupe.GetInt32() : 0;
                    var fail = root.TryGetProperty("failed_count", out var fe) ? fe.GetInt32() : 0;
                    var del = root.TryGetProperty("deleted_source_count", out var de) ? de.GetInt32() : 0;
                    var errs = new List<string>();
                    if (root.TryGetProperty("errors", out var ee) && ee.ValueKind == JsonValueKind.Array)
                    {
                        foreach (var el in ee.EnumerateArray())
                        {
                            var s = el.GetString();
                            if (!string.IsNullOrEmpty(s)) errs.Add(s);
                        }
                    }
                    var summary = del > 0
                        ? $"Imported {imp} files ({dup} duplicates skipped, {fail} failed, {del} deleted from source)"
                        : $"Imported {imp} files ({dup} duplicates skipped, {fail} failed)";
                    StatusText.Text = summary;
                    if (fail > 0 || errs.Count > 0)
                    {
                        StatusBanner.Severity = fail > 0 ? InfoBarSeverity.Error : InfoBarSeverity.Warning;
                        StatusBanner.Title = fail > 0 ? $"Import Completed with {fail} Failure(s)" : "Import Notice";
                        var details = errs.Count > 0 ? string.Join(" | ", errs.Take(4)) : $"{fail} item(s) failed.";
                        if (errs.Count > 4) details += $" (+{errs.Count - 4} more)";
                        StatusBanner.Message = $"{summary}. {details}";
                    }
                    else
                    {
                        StatusBanner.Severity = InfoBarSeverity.Success;
                        StatusBanner.Title = "Import Complete";
                        StatusBanner.Message = summary;
                    }
                }
                else
                {
                    StatusBanner.Severity = InfoBarSeverity.Success;
                    StatusBanner.Title = "Complete";
                    StatusBanner.Message = $"Finished: {type}";
                }
                StatusBanner.IsOpen = true;
            }
            OnScanClick(this, new RoutedEventArgs());
        }
        else if (type == "places_list")
        {
            _places.Clear();
            if (root.TryGetProperty("places", out var arr) && arr.ValueKind == JsonValueKind.Array)
            {
                foreach (var pl in arr.EnumerateArray())
                {
                    var name = pl.TryGetProperty("name", out var n) ? n.GetString() : null;
                    var count = pl.TryGetProperty("count", out var c) ? c.GetInt32() : 0;
                    if (!string.IsNullOrEmpty(name)) _places.Add((name!, count));
                }
            }
            if (_selectedPlace is not null && !_places.Any(p => p.Name == _selectedPlace))
            {
                _selectedPlace = null;
            }
            RefreshPlacesBox();
            if (_places.Count > 0 && _items.Count > 0 && !_items.Any(i => !string.IsNullOrEmpty(i.Location)) && !_didRescanForPlaces)
            {
                _didRescanForPlaces = true;
                OnScanClick(this, new RoutedEventArgs());
            }
        }
        else if (type == "update_status")
        {
            _updateChecking = false;
            _updateAvailable = root.TryGetProperty("update_available", out var ua) && ua.GetBoolean();
            _updateLatestVersion = root.TryGetProperty("latest_version", out var lv) ? lv.GetString() ?? "" : "";
            _updateReleaseNotes = root.TryGetProperty("release_notes", out var rn) ? rn.GetString() ?? "" : "";
            _updateAssetName = root.TryGetProperty("asset_name", out var an) ? an.GetString() ?? "" : "";
            _updateAssetUrl = root.TryGetProperty("asset_url", out var au) ? au.GetString() ?? "" : "";
            _updatePackageType = root.TryGetProperty("package_type", out var pt) ? pt.GetString() ?? "" : "";
            _updatePackageLabel = root.TryGetProperty("package_label", out var pl) ? pl.GetString() ?? "" : "";
            _updateStatusText = _updateAvailable
                ? $"Update available: v{_updateLatestVersion} ({_updatePackageLabel})"
                : (!string.IsNullOrEmpty(_updateLatestVersion) ? $"Up to date (v{_updateLatestVersion})" : "");
            _updateRefreshUi?.Invoke();
        }
        else if (type == "update_progress")
        {
            var dl = root.TryGetProperty("downloaded_bytes", out var d) ? d.GetDouble() : 0;
            var tot = root.TryGetProperty("total_bytes", out var t) ? t.GetDouble() : 0;
            _updateDownloading = true;
            _updateProgress = tot > 0 ? Math.Min(1.0, dl / tot) : 0;
            _updateStatusText = tot > 0
                ? $"Downloading update: {dl / (1024 * 1024):F1} / {tot / (1024 * 1024):F1} MB"
                : "Downloading update...";
            _updateRefreshUi?.Invoke();
        }
        else if (type == "update_ready_to_relaunch")
        {
            _updateDownloading = false;
            _updateProgress = 1.0;
            _updateStatusText = root.TryGetProperty("message", out var msg) ? msg.GetString() ?? "Update ready." : "Update ready.";
            _updateRefreshUi?.Invoke();
            DispatcherQueue.TryEnqueue(async () =>
            {
                await Task.Delay(400);
                Application.Current.Exit();
            });
        }
        else if (type == "ai_status")
        {
            _aiReady = root.TryGetProperty("ready", out var r) && r.GetBoolean();
            _aiModelsBytes = root.TryGetProperty("models_bytes", out var mb) ? mb.GetUInt64() : 0;
            _aiDbPackId = root.TryGetProperty("db_pack_id", out var dp) ? dp.GetString() : null;
            _aiLightReady = root.TryGetProperty("light_ready", out var lr) ? lr.GetBoolean() : _aiLightReady;
            _aiAccurateReady = root.TryGetProperty("accurate_ready", out var ar) ? ar.GetBoolean() : _aiAccurateReady;
            _aiUltraReady = root.TryGetProperty("ultra_ready", out var ur) ? ur.GetBoolean() : _aiUltraReady;
            _aiLightBytes = root.TryGetProperty("light_bytes", out var lb) ? lb.GetUInt64() : _aiLightBytes;
            _aiAccurateBytes = root.TryGetProperty("accurate_bytes", out var ab) ? ab.GetUInt64() : _aiAccurateBytes;
            _aiUltraBytes = root.TryGetProperty("ultra_bytes", out var ub) ? ub.GetUInt64() : _aiUltraBytes;
            _aiIndexedCount = root.TryGetProperty("indexed_count", out var ic) ? ic.GetInt32() : 0;
            _aiTotalCount = root.TryGetProperty("total_count", out var tc) ? tc.GetInt32() : 0;
            _aiVideoIndexedCount = root.TryGetProperty("video_indexed_count", out var vic) ? vic.GetInt32() : 0;
            _aiVideoTotalCount = root.TryGetProperty("video_total_count", out var vtc) ? vtc.GetInt32() : 0;
            _aiPeopleCount = root.TryGetProperty("people_count", out var pc) ? pc.GetInt32() : 0;
            _aiDbBytes = root.TryGetProperty("ai_db_bytes", out var db) ? db.GetUInt64() : 0;
            _aiIndexing = root.TryGetProperty("indexing", out var ix) && ix.GetBoolean();
            _aiDownloading = false;
            if (SearchBox is not null)
            {
                SearchBox.PlaceholderText = (_aiEnabled && (_aiIndexedCount + _aiVideoIndexedCount) > 0)
                    ? "Search photos, videos, or describe scene... (Ctrl+F)"
                    : "Search photos (Ctrl+F)";
            }
            _aiSettingsRefreshUi?.Invoke();
            UpdateAiPromptBanner();
        }
        else if (type == "ai_download_progress")
        {
            var dl = root.TryGetProperty("downloaded_bytes", out var d) ? d.GetDouble() : 0;
            var tot = root.TryGetProperty("total_bytes", out var t) ? t.GetDouble() : 0;
            var file = root.TryGetProperty("file", out var f) ? (f.GetString() ?? "") : "";
            _aiDownloading = true;
            _aiDownloadProgress = tot > 0 ? Math.Min(1.0, dl / tot) : 0;
            _aiDownloadDetail = $"Downloading {file}: {dl / (1024 * 1024):F1} / {tot / (1024 * 1024):F1} MB";
            _aiSettingsRefreshUi?.Invoke();
            UpdateAiPromptBanner();
        }
        else if (type == "ai_download_complete")
        {
            _aiDownloading = false;
            _aiDownloadProgress = 1.0;
            _aiDownloadDetail = "";
            _aiReady = root.TryGetProperty("ready", out var r) && r.GetBoolean();
            _aiModelsBytes = root.TryGetProperty("models_bytes", out var mb) ? mb.GetUInt64() : 0;
            _aiLightReady = root.TryGetProperty("light_ready", out var lr) ? lr.GetBoolean() : _aiLightReady;
            _aiAccurateReady = root.TryGetProperty("accurate_ready", out var ar) ? ar.GetBoolean() : _aiAccurateReady;
            _aiSettingsRefreshUi?.Invoke();
            UpdateAiPromptBanner();
        }
        else if (type == "ai_index_progress")
        {
            _aiIndexing = true;
            _aiIndexDone = root.TryGetProperty("indexed", out var ic) ? ic.GetInt32() : 0;
            _aiIndexTotal = root.TryGetProperty("total", out var tc) ? tc.GetInt32() : 0;
            _aiSettingsRefreshUi?.Invoke();
            UpdateAiPromptBanner();
        }
        else if (type == "ai_index_complete")
        {
            _aiIndexing = false;
            _aiIndexedCount = root.TryGetProperty("indexed", out var ic) ? ic.GetInt32() : 0;
            _aiTotalCount = root.TryGetProperty("total", out var tc) ? tc.GetInt32() : 0;
            _aiVideoIndexedCount = root.TryGetProperty("video_indexed", out var vic) ? vic.GetInt32() : 0;
            _aiVideoTotalCount = root.TryGetProperty("video_total", out var vtc) ? vtc.GetInt32() : 0;
            _aiPeopleCount = root.TryGetProperty("people_count", out var pc) ? pc.GetInt32() : 0;
            _aiDbBytes = root.TryGetProperty("ai_db_bytes", out var db) ? db.GetUInt64() : 0;
            var failed = root.TryGetProperty("failed", out var fl) ? fl.GetInt32() : 0;
            var cancelled = root.TryGetProperty("cancelled", out var cx) && cx.GetBoolean();
            if (!cancelled && failed > 0)
            {
                _aiUnindexedDismissed = true;
                var samples = new List<string>();
                if (root.TryGetProperty("failed_samples", out var fsArr) && fsArr.ValueKind == JsonValueKind.Array)
                {
                    foreach (var s in fsArr.EnumerateArray())
                    {
                        var str = s.GetString();
                        if (!string.IsNullOrEmpty(str)) samples.Add(str);
                    }
                }
                var detail = samples.Count > 0 ? $" ({string.Join(", ", samples)})" : "";
                _aiNoticeMessage = $"AI indexing skipped {failed} unreadable file(s){detail}";
                StatusText.Text = _aiNoticeMessage;
            }
            else if (!cancelled && (_aiIndexedCount < _aiTotalCount || _aiVideoIndexedCount < _aiVideoTotalCount))
            {
                _aiUnindexedDismissed = true;
                _aiNoticeMessage = "Some backed-up items could not be AI indexed.";
                StatusText.Text = _aiNoticeMessage;
            }
            _aiSettingsRefreshUi?.Invoke();
            UpdateAiPromptBanner();
        }
        else if (type == "ai_people_list")
        {
            _aiPeople.Clear();
            if (root.TryGetProperty("people", out var arr) && arr.ValueKind == JsonValueKind.Array)
            {
                foreach (var p in arr.EnumerateArray())
                {
                    var cid = p.GetProperty("cluster_id").GetInt64();
                    var name = p.TryGetProperty("name", out var n) ? (n.GetString() ?? "") : "";
                    var cnt = p.TryGetProperty("photo_count", out var c) ? c.GetInt32() : 0;
                    var dest = p.TryGetProperty("cover_dest_name", out var cd) ? cd.GetString() : null;
                    var cx = p.TryGetProperty("cover_x", out var vx) ? (float)vx.GetDouble() : 0f;
                    var cy = p.TryGetProperty("cover_y", out var vy) ? (float)vy.GetDouble() : 0f;
                    var cw = p.TryGetProperty("cover_w", out var vw) ? (float)vw.GetDouble() : 0f;
                    var ch = p.TryGetProperty("cover_h", out var vh) ? (float)vh.GetDouble() : 0f;
                    var card = new PersonCardView(cid, name, cnt, dest, cx, cy, cw, ch);
                    if (_avatarPaths.TryGetValue(cid, out var av) && File.Exists(av))
                    {
                        var bmp = new BitmapImage { DecodePixelWidth = 192 };
                        bmp.UriSource = new Uri(av);
                        card.AvatarImage = bmp;
                    }
                    _aiPeople.Add(card);
                }
            }
            _aiPeopleCount = _aiPeople.Count;
            if (_selectedPersonClusterId is long sel && !_aiPeople.Any(p => p.ClusterId == sel))
            {
                _selectedPersonClusterId = null;
                _personFilterPaths.Clear();
            }
            RefreshPeopleBar();
            if (_activeSection == "people" && _selectedPersonClusterId is null)
            {
                RefreshPeopleGrid();
            }
        }
        else if (type == "ai_face_avatar_ready")
        {
            if (root.TryGetProperty("cluster_id", out var c)
                && root.TryGetProperty("avatar_path", out var ap))
            {
                var cid = c.GetInt64();
                var path = ap.GetString();
                if (!string.IsNullOrEmpty(path) && File.Exists(path))
                {
                    _avatarPaths[cid] = path;
                    var bmp = new BitmapImage { DecodePixelWidth = 192 };
                    bmp.UriSource = new Uri(path);
                    var card = _aiPeople.FirstOrDefault(p => p.ClusterId == cid);
                    if (card is not null) card.AvatarImage = bmp;
                    if (_selectedPersonClusterId == cid && PersonDetailAvatar is not null)
                    {
                        PersonDetailAvatar.Source = bmp;
                    }
                }
            }
        }
        else if (type == "ai_person_photos")
        {
            if (root.TryGetProperty("cluster_id", out var c)
                && root.TryGetProperty("remote_paths", out var arr)
                && arr.ValueKind == JsonValueKind.Array)
            {
                var cid = c.GetInt64();
                var set = new HashSet<string>();
                foreach (var rp in arr.EnumerateArray())
                {
                    var s = rp.GetString();
                    if (!string.IsNullOrEmpty(s)) set.Add(s);
                }
                _personPathsCache[cid] = set;
                if (cid == _loadingPersonClusterId || cid == _selectedPersonClusterId)
                {
                    _loadingPersonClusterId = null;
                    _selectedPersonClusterId = cid;
                    _personFilterPaths.Clear();
                    foreach (var s in set) _personFilterPaths.Add(s);
                    RefreshPeopleBar();
                    RefreshViews();
                }
            }
        }
        else if (type == "ai_search_results")
        {
            _aiSearchScores.Clear();
            _aiSearchQuery = root.TryGetProperty("query", out var q) ? (q.GetString() ?? "") : "";
            if (root.TryGetProperty("matches", out var arr) && arr.ValueKind == JsonValueKind.Array)
            {
                foreach (var m in arr.EnumerateArray())
                {
                    if (m.TryGetProperty("remote_path", out var rp) && m.TryGetProperty("score", out var sc))
                    {
                        var key = rp.GetString();
                        if (!string.IsNullOrEmpty(key)) _aiSearchScores[key] = sc.GetDouble();
                    }
                }
            }
            RefreshViews();
        }
        else if (type == "drive_disconnected")
        {
            SetRunning(false);
            _aiIndexing = false;
            _isDriveDisconnected = true;
            var path = root.TryGetProperty("backup_dir", out var bd) ? (bd.GetString() ?? _backupDir ?? "") : (_backupDir ?? "");
            StatusText.Text = $"External drive disconnected ({Path.GetFileName(path)})";
            UpdateFolderGateUI();
        }
        else if (type == "mirror_complete")
        {
            var cp = root.TryGetProperty("copied_count", out var c) ? c.GetInt32() : 0;
            var sk = root.TryGetProperty("skipped_count", out var s) ? s.GetInt32() : 0;
            var fl = root.TryGetProperty("failed_count", out var f) ? f.GetInt32() : 0;
            StatusText.Text = $"Mirror done: {cp} copied, {sk} already present, {fl} failed";
        }
        else if (type == "export_complete")
        {
            var ex = root.TryGetProperty("exported_count", out var e) ? e.GetInt32() : 0;
            var fl = root.TryGetProperty("failed_count", out var f) ? f.GetInt32() : 0;
            StatusText.Text = $"Exported {ex} file(s)" + (fl > 0 ? $" ({fl} failed)" : "");
        }
        else if (type == "ai_skipped_list")
        {
            var lines = new List<string>();
            if (root.TryGetProperty("items", out var arr) && arr.ValueKind == JsonValueKind.Array)
            {
                foreach (var it in arr.EnumerateArray())
                {
                    var rp = it.TryGetProperty("rel_path", out var p) ? p.GetString() : "";
                    var rs = it.TryGetProperty("reason", out var r) ? r.GetString() : "";
                    lines.Add($"{rp} ({rs})");
                }
            }
            var dlg = new ContentDialog
            {
                Title = $"Unreadable Files ({lines.Count})",
                Content = new TextBlock { Text = lines.Count == 0 ? "No unreadable files recorded." : string.Join("\n", lines), TextWrapping = TextWrapping.Wrap, IsTextSelectionEnabled = true },
                CloseButtonText = "Done",
                XamlRoot = Content.XamlRoot
            };
            _ = dlg.ShowAsync();
        }
        else if (type == "ai_duplicates_list")
        {
            var lines = new List<string>();
            if (root.TryGetProperty("groups", out var arr) && arr.ValueKind == JsonValueKind.Array)
            {
                foreach (var g in arr.EnumerateArray())
                {
                    if (g.TryGetProperty("items", out var items) && items.ValueKind == JsonValueKind.Array)
                    {
                        var names = new List<string>();
                        foreach (var it in items.EnumerateArray())
                        {
                            var dn = it.TryGetProperty("dest_name", out var d) ? d.GetString() : "";
                            names.Add(dn ?? "");
                        }
                        if (names.Count > 1) lines.Add(string.Join("  ≈  ", names));
                    }
                }
            }
            var dlg = new ContentDialog
            {
                Title = $"Near-Duplicate Groups ({lines.Count})",
                Content = new TextBlock { Text = lines.Count == 0 ? "No near-duplicates found (similarity >= 0.96 within 24h)." : string.Join("\n\n", lines.Take(25)), TextWrapping = TextWrapping.Wrap, IsTextSelectionEnabled = true },
                CloseButtonText = "Done",
                XamlRoot = Content.XamlRoot
            };
            _ = dlg.ShowAsync();
        }
        else if (type == "error")
        {
            var wasAiBusy = _aiDownloading || _aiIndexing;
            _aiDownloading = false;
            _aiIndexing = false;
            _aiSettingsRefreshUi?.Invoke();
            var msg = root.GetProperty("message").GetString() ?? "Unknown error";
            if (wasAiBusy)
            {
                _aiNoticeMessage = $"AI error: {msg}";
                UpdateAiPromptBanner();
            }
            if (_isImporting)
            {
                StatusText.Text = $"Warning: {msg}";
            }
            else
            {
                SetRunning(false);
                StatusBanner.Severity = InfoBarSeverity.Error;
                StatusBanner.Title = "Error";
                StatusBanner.Message = msg;
                StatusBanner.IsOpen = true;
            }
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
        var useAi = _aiEnabled && _aiReady && (_aiIndexedCount + _aiVideoIndexedCount) > 0 && query.Length >= 2
            && _aiSearchQuery == query && _aiSearchScores.Count > 0;
        var inPersonDetail = _activeSection == "people" && _selectedPersonClusterId is not null;
        var matches = _items.Where(i =>
        {
            var isAae = i.Name.EndsWith(".aae", StringComparison.OrdinalIgnoreCase);
            var statusOk = inPersonDetail ? !isAae : filterIdx switch
            {
                1 => !isAae && i.Status == "pending",
                2 => !isAae && i.Status == "backed_up",
                3 => !isAae && i.Status == "archived",
                4 => i.Status == "failed",
                5 => isAae,
                _ => !isAae
            };
            if (!statusOk) return false;
            if (!inPersonDetail && _selectedPlace is not null && i.Location != _selectedPlace) return false;
            if (inPersonDetail && !_personFilterPaths.Contains(i.RemotePath)) return false;
            if (string.IsNullOrEmpty(query)) return true;
            if (i.Name.Contains(query, StringComparison.OrdinalIgnoreCase)) return true;
            if (!string.IsNullOrEmpty(i.Location) && i.Location.Contains(query, StringComparison.OrdinalIgnoreCase)) return true;
            return useAi && _aiSearchScores.ContainsKey(i.RemotePath);
        });
        _filtered = useAi
            ? matches.OrderByDescending(i =>
                (i.Name.Contains(query, StringComparison.OrdinalIgnoreCase) ? 10.0 : 0.0)
                + (_aiSearchScores.TryGetValue(i.RemotePath, out var sc) ? sc : 0.0))
                .ThenByDescending(i => i.MtimeSecs).ToList()
            : (_sortMode switch
            {
                "oldest" => matches.OrderBy(i => i.MtimeSecs).ThenBy(i => i.Name, StringComparer.OrdinalIgnoreCase),
                "name" => matches.OrderBy(i => i.Name, StringComparer.OrdinalIgnoreCase),
                "largest" => matches.OrderByDescending(i => i.Size).ThenByDescending(i => i.MtimeSecs),
                _ => matches.OrderByDescending(i => i.MtimeSecs).ThenBy(i => i.Name, StringComparer.OrdinalIgnoreCase),
            }).ToList();

        PhotoGrid.ItemsSource = _filtered;
        PhotoTable.ItemsSource = _filtered;
        RefreshYearBox();
        UpdateEmptyState();
    }

    private void UpdateEmptyState()
    {
        if (EmptyState is null) return;
        if (_activeSection == "people" && _selectedPersonClusterId is null && !string.IsNullOrEmpty(_backupDir))
        {
            EmptyState.Visibility = Visibility.Collapsed;
            return;
        }
        if (_activeUdid is null)
        {
            EmptyState.Visibility = Visibility.Visible;
            EmptyIcon.Glyph = "\uE8EA";
            EmptyTitle.Text = "No Device or Backup Selected";
            EmptyDesc.Text = "Select a saved backup folder from the left sidebar to import folders/.zip archives offline, or plug in an iPhone, iPad, or Android phone via USB.";
            EmptyActionBtn.Visibility = Visibility.Collapsed;
            EmptyAddFolderBtn.Visibility = Visibility.Visible;
            return;
        }
        if (string.IsNullOrEmpty(_backupDir))
        {
            EmptyState.Visibility = Visibility.Visible;
            EmptyIcon.Glyph = "\uE838";
            EmptyTitle.Text = $"Choose Backup Folder for {ActiveDeviceName()}";
            EmptyDesc.Text = "Each device is locked to its own folder with a portable SQLite index and BLAKE3 deduplication.";
            EmptyActionBtn.Visibility = Visibility.Visible;
            EmptyAddFolderBtn.Visibility = Visibility.Collapsed;
            return;
        }
        EmptyActionBtn.Visibility = Visibility.Collapsed;
        EmptyAddFolderBtn.Visibility = Visibility.Collapsed;
        if (_filtered.Count > 0)
        {
            EmptyState.Visibility = Visibility.Collapsed;
            return;
        }
        EmptyState.Visibility = Visibility.Visible;
        if (_isRunning && _isImporting)
        {
            EmptyIcon.Glyph = "\uE8B7";
            EmptyTitle.Text = "Importing Folders & .zip Archives...";
            EmptyDesc.Text = "Scanning local files, recovering EXIF dates, checking BLAKE3 hashes for duplicates, and copying into your backup folder.";
        }
        else if (_isRunning && _isVerifying)
        {
            EmptyIcon.Glyph = "\uE73E";
            EmptyTitle.Text = "Verifying BLAKE3 Hashes...";
            EmptyDesc.Text = "Checking local backup files against index.db integrity hashes.";
        }
        else if (_isRunning)
        {
            EmptyIcon.Glyph = "\uE896";
            EmptyTitle.Text = "Backing Up Photos...";
            EmptyDesc.Text = "Originals are being transferred and hashed with BLAKE3.";
        }
        else if (_isDriveDisconnected)
        {
            EmptyIcon.Glyph = "\uEDA2";
            EmptyTitle.Text = "External Drive Disconnected";
            EmptyDesc.Text = $"Connect the external drive containing {_backupDir}, then click Scan.";
        }
        else if (_items.Count == 0)
        {
            EmptyIcon.Glyph = "\uE8EA";
            EmptyTitle.Text = "Ready to Scan";
            EmptyDesc.Text = IsOffline()
                ? $"Click Scan to load backed-up photos in {ActiveDeviceName()}, or use Import to add folders/.zip files."
                : $"Click Scan to load photos from {ActiveDeviceName()}.";
        }
        else if (!string.IsNullOrWhiteSpace(SearchBox?.Text))
        {
            var qTrim = SearchBox.Text.Trim();
            EmptyIcon.Glyph = "\uE721";
            if (_aiEnabled && (_aiIndexedCount + _aiVideoIndexedCount) == 0 && !_aiIndexing)
            {
                EmptyTitle.Text = "No AI Index Yet";
                EmptyDesc.Text = _aiReady
                    ? "Index your backed-up photos to search by scene, people, or objects."
                    : "Download AI models in Settings to enable semantic search.";
            }
            else
            {
                EmptyTitle.Text = "No Matches";
                EmptyDesc.Text = (FilterBox.SelectedIndex == 1 && _aiEnabled)
                    ? $"No items match \"{qTrim}\". AI search applies to backed-up or on-disk files only."
                    : $"No photos or videos match \"{qTrim}\".";
            }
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

    private void RefreshPlacesBox()
    {
        if (PlacesBox is null) return;
        if (_places.Count == 0 || _activeSection != "photos")
        {
            PlacesBox.Visibility = Visibility.Collapsed;
            return;
        }
        PlacesBox.SelectionChanged -= OnPlaceChanged;
        PlacesBox.Items.Clear();
        PlacesBox.Items.Add("All Places");
        int selIdx = 0;
        for (int idx = 0; idx < _places.Count; idx++)
        {
            var p = _places[idx];
            PlacesBox.Items.Add($"{p.Name} ({p.Count})");
            if (_selectedPlace == p.Name) selIdx = idx + 1;
        }
        PlacesBox.SelectedIndex = selIdx;
        PlacesBox.Visibility = Visibility.Visible;
        PlacesBox.SelectionChanged += OnPlaceChanged;
    }

    private void OnPlaceChanged(object sender, SelectionChangedEventArgs e)
    {
        if (PlacesBox is null) return;
        var idx = PlacesBox.SelectedIndex;
        _selectedPlace = (idx > 0 && idx - 1 < _places.Count) ? _places[idx - 1].Name : null;
        RefreshViews();
        RequestMissingThumbnails();
    }

    private void OnSortChanged(object sender, SelectionChangedEventArgs e)
    {
        if (SortBox is null) return;
        _sortMode = SortBox.SelectedIndex switch
        {
            1 => "oldest",
            2 => "name",
            3 => "largest",
            _ => "newest"
        };
        RefreshViews();
        RequestMissingThumbnails();
    }

    private void RefreshYearBox()
    {
        if (YearBox is null) return;
        _years.Clear();
        var set = new HashSet<int>();
        foreach (var item in _filtered)
        {
            if (item.MtimeSecs <= 0) continue;
            var yr = DateTimeOffset.FromUnixTimeSeconds(item.MtimeSecs).UtcDateTime.Year;
            if (yr >= 1970 && yr <= 2100) set.Add(yr);
        }
        _years.AddRange(set.OrderByDescending(y => y));
        if (_years.Count == 0 || _activeSection != "photos")
        {
            YearBox.Visibility = Visibility.Collapsed;
            return;
        }
        YearBox.SelectionChanged -= OnYearChanged;
        YearBox.Items.Clear();
        YearBox.Items.Add("Jump to Year");
        foreach (var y in _years) YearBox.Items.Add(y.ToString());
        YearBox.SelectedIndex = 0;
        YearBox.Visibility = Visibility.Visible;
        YearBox.SelectionChanged += OnYearChanged;
    }

    private void OnYearChanged(object sender, SelectionChangedEventArgs e)
    {
        if (YearBox is null) return;
        var idx = YearBox.SelectedIndex;
        if (idx <= 0 || idx - 1 >= _years.Count) return;
        int targetYear = _years[idx - 1];
        var target = _filtered.FirstOrDefault(i =>
            i.MtimeSecs > 0 && DateTimeOffset.FromUnixTimeSeconds(i.MtimeSecs).UtcDateTime.Year == targetYear);
        if (target is not null)
        {
            if (PhotoTable.Visibility == Visibility.Visible)
                PhotoTable.ScrollIntoView(target, ScrollIntoViewAlignment.Leading);
            else
                PhotoGrid.ScrollIntoView(target, ScrollIntoViewAlignment.Leading);
        }
        YearBox.SelectionChanged -= OnYearChanged;
        YearBox.SelectedIndex = 0;
        YearBox.SelectionChanged += OnYearChanged;
    }
    private void OnSearchChanged(object sender, TextChangedEventArgs e)
    {
        var query = (SearchBox?.Text ?? "").Trim();
        if (!_aiEnabled || !_aiReady || (_aiIndexedCount + _aiVideoIndexedCount) == 0 || query.Length < 2)
        {
            _aiSearchQuery = "";
            _aiSearchScores.Clear();
            _aiSearchTimer?.Stop();
        }
        else if (_activeUdid is not null && !string.IsNullOrEmpty(_backupDir))
        {
            if (_aiSearchTimer is null)
            {
                _aiSearchTimer = DispatcherQueue.CreateTimer();
                _aiSearchTimer.Interval = TimeSpan.FromMilliseconds(220);
                _aiSearchTimer.IsRepeating = false;
                _aiSearchTimer.Tick += (_, _) =>
                {
                    var qNow = (SearchBox?.Text ?? "").Trim();
                    if (_aiEnabled && _aiReady && (_aiIndexedCount + _aiVideoIndexedCount) > 0 && qNow.Length >= 2
                        && _activeUdid is not null && !string.IsNullOrEmpty(_backupDir))
                    {
                        EnsureWorkerStarted();
                        _worker?.Send(new { type = "ai_search", udid = _activeUdid, backup_dir = _backupDir, query = qNow, limit = 200, pack_id = _aiPackId });
                    }
                };
            }
            _aiSearchTimer.Stop();
            _aiSearchTimer.Start();
        }
        RefreshViews();
    }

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
        var inPersonDetail = _activeSection == "people" && _selectedPersonClusterId is not null;
        if (PersonMoveSelBtn is not null) PersonMoveSelBtn.Visibility = inPersonDetail && count > 0 && _aiPeople.Count > 1 ? Visibility.Visible : Visibility.Collapsed;
        if (PersonUnassignSelBtn is not null) PersonUnassignSelBtn.Visibility = inPersonDetail && count > 0 ? Visibility.Visible : Visibility.Collapsed;

        var idx = listControl.SelectedIndex;
        if (idx >= 0 && idx < _filtered.Count)
        {
            _selectedItem = _filtered[idx];
            if (InspMovePersonBtn is not null) InspMovePersonBtn.Visibility = inPersonDetail && _aiPeople.Count > 1 ? Visibility.Visible : Visibility.Collapsed;
            if (InspNotPersonBtn is not null) InspNotPersonBtn.Visibility = inPersonDetail ? Visibility.Visible : Visibility.Collapsed;
            InspName.Text = _selectedItem.Name;
            var locSuffix = !string.IsNullOrEmpty(_selectedItem.Location) ? $" • {_selectedItem.Location}" : "";
            InspMeta.Text = $"{_selectedItem.Type} • {_selectedItem.SizeLabel} • {_selectedItem.StatusLabel}{locSuffix}";
            if (InspMetadataPanel is not null)
            {
                InspMetadataPanel.Children.Clear();
                void AddMetaRow(string label, string value)
                {
                    var grid = new Grid { ColumnSpacing = 8 };
                    grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(68) });
                    grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
                    var lbl = new TextBlock
                    {
                        Text = label,
                        Style = Application.Current.Resources["CaptionTextBlockStyle"] as Style,
                        Foreground = Application.Current.Resources["TextFillColorSecondaryBrush"] as Brush
                    };
                    var val = new TextBlock
                    {
                        Text = value,
                        Style = Application.Current.Resources["CaptionTextBlockStyle"] as Style,
                        TextWrapping = TextWrapping.Wrap,
                        IsTextSelectionEnabled = true
                    };
                    Grid.SetColumn(val, 1);
                    grid.Children.Add(lbl);
                    grid.Children.Add(val);
                    InspMetadataPanel.Children.Add(grid);
                }
                if (_selectedItem.MtimeSecs > 0)
                {
                    var dt = DateTimeOffset.FromUnixTimeSeconds(_selectedItem.MtimeSecs).ToLocalTime();
                    AddMetaRow("Date", dt.ToString("MMM d, yyyy h:mm tt"));
                }
                AddMetaRow("Type", _selectedItem.Type);
                AddMetaRow("Size", _selectedItem.SizeLabel);
                AddMetaRow("Status", _selectedItem.StatusLabel);
                if (!string.IsNullOrEmpty(_selectedItem.Location)) AddMetaRow("Location", _selectedItem.Location);
                if (!string.IsNullOrEmpty(_selectedItem.DestName)) AddMetaRow("Path", _selectedItem.DestName);
            }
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

    private void OnPreviewClick(object sender, RoutedEventArgs e)
    {
        if (_backupDir is not null && _selectedItem?.DestName is { Length: > 0 } dest)
        {
            var path = Path.Combine(_backupDir, dest);
            if (File.Exists(path))
            {
                try
                {
                    Process.Start(new ProcessStartInfo(path) { UseShellExecute = true });
                }
                catch { }
            }
        }
    }

    private void OnQuickVerifyClick(object sender, RoutedEventArgs e)
    {
        if (_activeUdid is null || string.IsNullOrEmpty(_backupDir)) return;
        EnsureWorkerStarted();
        _worker?.Send(new { type = "verify_backup", udid = _activeUdid, backup_dir = _backupDir, prune_orphan_aae = _pruneOrphanAae, sample_limit = 200 });
    }

    private async void OnMirrorDriveClick(object sender, RoutedEventArgs e)
    {
        if (_activeUdid is null || string.IsNullOrEmpty(_backupDir)) return;
        var picker = new FolderPicker();
        picker.FileTypeFilter.Add("*");
        InitializeWithWindow.Initialize(picker, WindowNative.GetWindowHandle(this));
        var folder = await picker.PickSingleFolderAsync();
        if (folder is not null)
        {
            EnsureWorkerStarted();
            _worker?.Send(new { type = "mirror_backup", udid = _activeUdid, backup_dir = _backupDir, dest_dir = folder.Path });
        }
    }

    private void OnFindDuplicatesClick(object sender, RoutedEventArgs e)
    {
        if (_activeUdid is null || string.IsNullOrEmpty(_backupDir)) return;
        EnsureWorkerStarted();
        _worker?.Send(new { type = "ai_find_duplicates", udid = _activeUdid, backup_dir = _backupDir, min_similarity = 0.96, max_window_secs = 86400 });
    }

    private void OnUnreadableFilesClick(object sender, RoutedEventArgs e)
    {
        if (_activeUdid is null || string.IsNullOrEmpty(_backupDir)) return;
        EnsureWorkerStarted();
        _worker?.Send(new { type = "ai_list_skipped", udid = _activeUdid, backup_dir = _backupDir });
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
            error = string.IsNullOrEmpty(err) ? "Folder is locked to another device." : err;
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
            var monthSw = new ToggleSwitch { Header = "Organize New Backups by Month (YYYY/MM/)", IsOn = _organizeByMonth };
            var wifiSw = new ToggleSwitch { Header = "Allow Wi-Fi Sync (Experimental)", IsOn = _allowWifi };
            EnsureWorkerStarted();
            _worker?.Send(new { type = "ai_status", udid = _activeUdid ?? "global", backup_dir = _backupDir, pack_id = _aiPackId });
            var aiSw = new ToggleSwitch { Header = "Enable On-Device AI Search & People (Opt-In)", IsOn = _aiEnabled };
            var aiPackBox = new ComboBox { Header = "AI Model Pack", HorizontalAlignment = HorizontalAlignment.Stretch };
            aiPackBox.Items.Add("Light / Fast (~128 MB)");
            aiPackBox.Items.Add("Accurate (~432 MB)");
            aiPackBox.Items.Add("Ultra (~823 MB)");
            aiPackBox.SelectedIndex = _aiPackId == "ultra" ? 2 : (_aiPackId == "accurate" ? 1 : 0);
            var aiFacesSw = new ToggleSwitch { Header = "Detect Faces & People", IsOn = _aiFacesEnabled };
            var aiVideosSw = new ToggleSwitch { Header = "Index Video Keyframes", IsOn = _aiVideosEnabled };
            var aiDownloadBar = new ProgressBar { Maximum = 1.0, Value = _aiDownloadProgress, Visibility = _aiDownloading ? Visibility.Visible : Visibility.Collapsed };
            var aiStatusText = new TextBlock
            {
                Text = "100% offline semantic search, face clustering, and video keyframes. Switching packs clears existing vectors in the active folder.",
                TextWrapping = TextWrapping.Wrap,
                Style = Application.Current.Resources["CaptionTextBlockStyle"] as Style
            };
            var aiFolderText = new TextBlock
            {
                Style = Application.Current.Resources["CaptionTextBlockStyle"] as Style
            };
            var aiBtnRow = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
            var aiIndexBtn = new Button { Content = "Index Photos & Videos Now" };
            var aiClearIdxBtn = new Button { Content = "Remove Folder AI Index" };
            var aiRemoveUnusedBtn = new Button { Visibility = Visibility.Collapsed };
            var aiDeleteModelsBtn = new Button { Content = "Delete AI Models & Runtime" };
            aiBtnRow.Children.Add(aiIndexBtn);
            aiBtnRow.Children.Add(aiClearIdxBtn);
            aiBtnRow.Children.Add(aiRemoveUnusedBtn);
            aiBtnRow.Children.Add(aiDeleteModelsBtn);

            void RefreshAiUi()
            {
                aiSw.IsOn = _aiEnabled;
                aiPackBox.SelectedIndex = _aiPackId == "accurate" ? 1 : 0;
                aiFacesSw.Visibility = _aiEnabled ? Visibility.Visible : Visibility.Collapsed;
                aiVideosSw.Visibility = _aiEnabled ? Visibility.Visible : Visibility.Collapsed;
                aiDownloadBar.Visibility = _aiDownloading ? Visibility.Visible : Visibility.Collapsed;
                aiDownloadBar.Value = _aiDownloadProgress;
                if (_aiDownloading)
                {
                    aiStatusText.Text = _aiDownloadDetail;
                }
                else if (_aiReady)
                {
                    var label = _aiPackId == "accurate" ? "Accurate" : "Light / Fast";
                    aiStatusText.Text = $"{label} ready ({_aiModelsBytes / (1024.0 * 1024.0):F1} MB total). Turn off or delete models anytime.";
                }
                else
                {
                    var est = _aiPackId == "accurate" ? "~432 MB" : "~128 MB";
                    aiStatusText.Text = $"Pack not downloaded yet ({est} download when enabled).";
                }
                var unusedIsAcc = _aiPackId != "accurate";
                var unusedBytes = unusedIsAcc ? _aiAccurateBytes : _aiLightBytes;
                if (unusedBytes > 0)
                {
                    var unusedName = unusedIsAcc ? "Accurate" : "Light / Fast";
                    aiRemoveUnusedBtn.Content = $"Remove {unusedName} ({unusedBytes / (1024.0 * 1024.0):F0} MB)";
                    aiRemoveUnusedBtn.Visibility = Visibility.Visible;
                }
                else
                {
                    aiRemoveUnusedBtn.Visibility = Visibility.Collapsed;
                }
                var hasFolder = !string.IsNullOrEmpty(_backupDir) && _activeUdid is not null;
                var vidInfo = _aiVideoTotalCount > 0 ? $" • {_aiVideoIndexedCount}/{_aiVideoTotalCount} videos" : "";
                var pplInfo = _aiPeopleCount > 0 ? $" • {_aiPeopleCount} people" : "";
                aiFolderText.Text = hasFolder
                    ? $"Folder AI Index: {_aiIndexedCount}/{_aiTotalCount} photos{vidInfo}{pplInfo} ({_aiDbBytes / (1024.0 * 1024.0):F1} MB)"
                    : "Select or add a locked backup folder to index photos.";
                aiIndexBtn.Content = _aiIndexing ? "Pause Indexing" : "Index Photos & Videos Now";
                aiIndexBtn.IsEnabled = hasFolder && _aiEnabled && _aiReady;
                aiClearIdxBtn.IsEnabled = hasFolder && (_aiDbBytes > 0 || _aiIndexedCount > 0 || _aiVideoIndexedCount > 0);
                aiDeleteModelsBtn.IsEnabled = _aiReady || _aiModelsBytes > 0;
            }
            _aiSettingsRefreshUi = RefreshAiUi;
            RefreshAiUi();

            bool packUpdating = false;
            aiPackBox.SelectionChanged += async (_, _) =>
            {
                if (packUpdating) return;
                var target = aiPackBox.SelectedIndex == 2 ? "ultra" : (aiPackBox.SelectedIndex == 1 ? "accurate" : "light");
                if (target == _aiPackId) return;
                var clearExisting = false;
                if ((_aiIndexedCount > 0 || _aiDbBytes > 0) && !string.IsNullOrEmpty(_aiDbPackId) && _aiDbPackId != target)
                {
                    var confirm = new ContentDialog
                    {
                        Title = "Switch AI Model Pack?",
                        Content = "Switching AI model pack will clear this folder's existing AI index and face clusters so vectors never mix. You can re-index right after.",
                        PrimaryButtonText = "Clear & Switch",
                        CloseButtonText = "Cancel",
                        XamlRoot = Content.XamlRoot
                    };
                    if (await confirm.ShowAsync() != ContentDialogResult.Primary)
                    {
                        packUpdating = true;
                        aiPackBox.SelectedIndex = _aiPackId == "accurate" ? 1 : 0;
                        packUpdating = false;
                        return;
                    }
                    clearExisting = true;
                }
                _aiPackId = target;
                SaveConfigs();
                EnsureWorkerStarted();
                if (clearExisting && _activeUdid is not null && !string.IsNullOrEmpty(_backupDir))
                {
                    _worker?.Send(new { type = "ai_clear_index", udid = _activeUdid, backup_dir = _backupDir });
                }
                var packReady = target == "ultra" ? _aiUltraReady : (target == "accurate" ? _aiAccurateReady : _aiLightReady);
                _aiReady = packReady;
                if (_aiEnabled && !packReady)
                {
                    _aiDownloading = true;
                    _aiDownloadDetail = "Starting download...";
                    _worker?.Send(new { type = "ai_download_models", udid = _activeUdid ?? "global", backup_dir = _backupDir, pack_id = target });
                }
                else
                {
                    _worker?.Send(new { type = "ai_status", udid = _activeUdid ?? "global", backup_dir = _backupDir, pack_id = target });
                }
                RefreshAiUi();
                UpdateAiPromptBanner();
            };
            aiRemoveUnusedBtn.Click += (_, _) =>
            {
                var other = _aiPackId == "accurate" ? "light" : "accurate";
                EnsureWorkerStarted();
                _worker?.Send(new { type = "ai_delete_models", udid = _activeUdid ?? "global", backup_dir = _backupDir, pack_id = other });
            };

            aiFacesSw.Toggled += (_, _) => { _aiFacesEnabled = aiFacesSw.IsOn; SaveConfigs(); };
            aiVideosSw.Toggled += (_, _) => { _aiVideosEnabled = aiVideosSw.IsOn; SaveConfigs(); UpdateAiPromptBanner(); };
            aiSw.Toggled += (_, _) =>
            {
                _aiEnabled = aiSw.IsOn;
                if (_aiEnabled) _aiPromptDismissed = false;
                SaveConfigs();
                if (_aiEnabled)
                {
                    if (!_aiReady)
                    {
                        _aiDownloading = true;
                        _aiDownloadDetail = "Starting download...";
                        EnsureWorkerStarted();
                        _worker?.Send(new { type = "ai_download_models", udid = _activeUdid ?? "global", backup_dir = _backupDir, pack_id = _aiPackId });
                    }
                }
                else
                {
                    _worker?.Send(new { type = "ai_pause_index", udid = _activeUdid ?? "global" });
                    _aiIndexing = false;
                    _selectedPersonClusterId = null;
                    _personFilterPaths.Clear();
                    _aiSearchQuery = "";
                    _aiSearchScores.Clear();
                    RefreshPeopleBar();
                    RefreshViews();
                }
                RefreshAiUi();
                UpdateAiPromptBanner();
            };
            aiIndexBtn.Click += (_, _) =>
            {
                if (_activeUdid is null || string.IsNullOrEmpty(_backupDir)) return;
                EnsureWorkerStarted();
                if (_aiIndexing)
                {
                    _aiIndexing = false;
                    _worker?.Send(new { type = "ai_pause_index", udid = _activeUdid });
                }
                else
                {
                    _aiIndexing = true;
                    _worker?.Send(new { type = "ai_start_index", udid = _activeUdid, backup_dir = _backupDir, index_faces = _aiFacesEnabled, index_videos = _aiVideosEnabled, pack_id = _aiPackId });
                }
                RefreshAiUi();
                UpdateAiPromptBanner();
            };
            aiClearIdxBtn.Click += (_, _) =>
            {
                if (_activeUdid is null || string.IsNullOrEmpty(_backupDir)) return;
                EnsureWorkerStarted();
                _aiIndexedCount = 0;
                _aiVideoIndexedCount = 0;
                _aiPeopleCount = 0;
                _aiPeople.Clear();
                _selectedPersonClusterId = null;
                _loadingPersonClusterId = null;
                _personFilterPaths.Clear();
                _personPathsCache.Clear();
                _aiDbBytes = 0;
                _aiSearchQuery = "";
                _aiSearchScores.Clear();
                _worker?.Send(new { type = "ai_clear_index", udid = _activeUdid, backup_dir = _backupDir });
                RefreshPeopleBar();
                RefreshViews();
                RefreshAiUi();
                UpdateAiPromptBanner();
            };
            aiDeleteModelsBtn.Click += (_, _) =>
            {
                _aiEnabled = false;
                _aiReady = false;
                _aiModelsBytes = 0;
                _aiDownloading = false;
                _aiIndexing = false;
                _aiPromptDismissed = true;
                _aiSearchQuery = "";
                _aiSearchScores.Clear();
                SaveConfigs();
                EnsureWorkerStarted();
                _worker?.Send(new { type = "ai_delete_models", udid = _activeUdid ?? "global", backup_dir = _backupDir });
                RefreshViews();
                RefreshAiUi();
                UpdateAiPromptBanner();
            };
            var migrateBtn = new Button
            {
                Content = "Reorganize Existing Files to Match Layout",
                IsEnabled = !string.IsNullOrEmpty(_backupDir)
            };
            migrateBtn.Click += (_, _) =>
            {
                if (_activeUdid is null || string.IsNullOrEmpty(_backupDir)) return;
                _organizeByMonth = monthSw.IsOn;
                _datePrefix = dateSw.IsOn;
                SaveConfigs();
                SetRunning(true, verifying: false);
                _worker?.Send(new
                {
                    type = "migrate_layout",
                    udid = _activeUdid,
                    backup_dir = _backupDir,
                    organize_by_month = _organizeByMonth,
                    date_prefix = _datePrefix
                });
            };
            var summaryLine = _lastBackupAt is long ts && ts > 0
                ? $"Dedup Saved: {_dedupSavedBytes / (1024.0 * 1024.0):F1} MB ({_dedupSavedCount} skipped) • Last Backup: {DateTimeOffset.FromUnixTimeSeconds(ts).LocalDateTime:g}"
                : $"Dedup Saved: {_dedupSavedBytes / (1024.0 * 1024.0):F1} MB ({_dedupSavedCount} skipped)";
            var summaryText = new TextBlock { Text = summaryLine, Style = Application.Current.Resources["CaptionTextBlockStyle"] as Style };
            var folderRow = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
            var folderBtn = new Button { Content = string.IsNullOrEmpty(_backupDir) ? "Choose Locked Folder..." : _backupDir };
            folderRow.Children.Add(folderBtn);
            bool removeRequested = false;
            ContentDialog? activeDlg = null;
            if (!string.IsNullOrEmpty(_backupDir) && _activeUdid is not null)
            {
                var removeBtn = new Button { Content = "Remove from List" };
                removeBtn.Click += (_, _) =>
                {
                    removeRequested = true;
                    activeDlg?.Hide();
                };
                folderRow.Children.Add(removeBtn);
            }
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
            var androidTipBanner = new InfoBar
            {
                IsOpen = true,
                IsClosable = false,
                Severity = InfoBarSeverity.Informational,
                Title = "Android USB File Transfer Tip",
                Message = "Plug in via USB and select File Transfer / MTP. Scans DCIM, Pictures, Movies, and Download across Internal storage and microSD without USB Debugging."
            };
            var aboutRow = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 12, Margin = new Thickness(0, 6, 0, 0) };
            var iconPath = Path.Combine(AppContext.BaseDirectory, "Assets", "icon.svg");
            if (File.Exists(iconPath))
            {
                aboutRow.Children.Add(new Image { Source = new SvgImageSource(new Uri(iconPath)), Width = 48, Height = 48 });
            }
            var aboutText = new StackPanel { VerticalAlignment = VerticalAlignment.Center };
            aboutText.Children.Add(new TextBlock { Text = "Universal PhotoBackup", Style = Application.Current.Resources["BodyStrongTextBlockStyle"] as Style });
            aboutText.Children.Add(new TextBlock { Text = $"Version {CurrentAppVersion()} • Rust + AFC / MTP + BLAKE3", Style = Application.Current.Resources["CaptionTextBlockStyle"] as Style });
            aboutRow.Children.Add(aboutText);

            var checkUpdateBtn = new Button { Content = "Check for Updates" };
            var installUpdateBtn = new Button { Content = "Update & Restart", Style = Application.Current.Resources["AccentButtonStyle"] as Style, Visibility = Visibility.Collapsed };
            var updateBar = new ProgressBar { Maximum = 1.0, Value = 0, Visibility = Visibility.Collapsed };
            var updateStatusTxt = new TextBlock { Style = Application.Current.Resources["CaptionTextBlockStyle"] as Style, TextWrapping = TextWrapping.Wrap };
            var updateNotesTxt = new TextBlock { Style = Application.Current.Resources["CaptionTextBlockStyle"] as Style, TextWrapping = TextWrapping.Wrap, Visibility = Visibility.Collapsed };
            void SyncUpdateUi()
            {
                checkUpdateBtn.IsEnabled = !_updateChecking && !_updateDownloading;
                checkUpdateBtn.Content = _updateChecking ? "Checking..." : "Check for Updates";
                installUpdateBtn.Visibility = (_updateAvailable && !string.IsNullOrEmpty(_updateAssetUrl) && !_updateDownloading)
                    ? Visibility.Visible : Visibility.Collapsed;
                if (_updateAvailable) installUpdateBtn.Content = $"Update to v{_updateLatestVersion}";
                updateBar.Visibility = _updateDownloading ? Visibility.Visible : Visibility.Collapsed;
                updateBar.Value = _updateProgress;
                updateStatusTxt.Text = _updateStatusText;
                updateNotesTxt.Text = _updateReleaseNotes;
                updateNotesTxt.Visibility = (_updateAvailable && !string.IsNullOrWhiteSpace(_updateReleaseNotes)) ? Visibility.Visible : Visibility.Collapsed;
            }
            _updateRefreshUi = SyncUpdateUi;
            SyncUpdateUi();
            checkUpdateBtn.Click += (_, _) =>
            {
                EnsureWorkerStarted();
                _updateChecking = true;
                _updateStatusText = "Checking GitHub Releases...";
                SyncUpdateUi();
                _worker?.Send(new
                {
                    type = "check_update",
                    current_version = CurrentAppVersion(),
                    flavor = "windows",
                    current_exe = Environment.ProcessPath
                });
            };
            installUpdateBtn.Click += (_, _) =>
            {
                if (string.IsNullOrEmpty(_updateAssetUrl)) return;
                EnsureWorkerStarted();
                _updateDownloading = true;
                _updateProgress = 0;
                _updateStatusText = "Starting update download...";
                SyncUpdateUi();
                _worker?.Send(new
                {
                    type = "install_update",
                    asset_url = _updateAssetUrl,
                    asset_name = _updateAssetName,
                    package_type = _updatePackageType,
                    current_exe = Environment.ProcessPath
                });
            };
            var updateBtnRow = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
            updateBtnRow.Children.Add(checkUpdateBtn);
            updateBtnRow.Children.Add(installUpdateBtn);

            var devicesPanel = new StackPanel { Spacing = 10, Padding = new Thickness(0, 8, 0, 8) };
            devicesPanel.Children.Add(folderRow);
            devicesPanel.Children.Add(autoSw);
            devicesPanel.Children.Add(vidSw);
            if (!IsActiveAndroid())
            {
                devicesPanel.Children.Add(aaeSw);
                devicesPanel.Children.Add(pruneSw);
            }
            devicesPanel.Children.Add(dateSw);
            devicesPanel.Children.Add(monthSw);
            devicesPanel.Children.Add(migrateBtn);
            devicesPanel.Children.Add(summaryText);

            var generalPanel = new StackPanel { Spacing = 10, Padding = new Thickness(0, 8, 0, 8) };
            generalPanel.Children.Add(wifiSw);

            var aiPanel = new StackPanel { Spacing = 10, Padding = new Thickness(0, 8, 0, 8) };
            aiPanel.Children.Add(aiSw);
            aiPanel.Children.Add(aiPackBox);
            aiPanel.Children.Add(aiFacesSw);
            aiPanel.Children.Add(aiVideosSw);
            aiPanel.Children.Add(aiDownloadBar);
            aiPanel.Children.Add(aiStatusText);
            aiPanel.Children.Add(aiFolderText);
            aiPanel.Children.Add(aiBtnRow);

            var aboutPanel = new StackPanel { Spacing = 10, Padding = new Thickness(0, 8, 0, 8) };
            aboutPanel.Children.Add(aboutRow);
            aboutPanel.Children.Add(updateBtnRow);
            aboutPanel.Children.Add(updateBar);
            aboutPanel.Children.Add(updateStatusTxt);
            aboutPanel.Children.Add(updateNotesTxt);
            aboutPanel.Children.Add(tipBanner);
            aboutPanel.Children.Add(androidTipBanner);

            var pivot = new Pivot { MinWidth = 520 };
            pivot.Items.Add(new PivotItem { Header = "Devices", Content = new ScrollViewer { Content = devicesPanel, MaxHeight = 420 } });
            pivot.Items.Add(new PivotItem { Header = "General", Content = new ScrollViewer { Content = generalPanel, MaxHeight = 420 } });
            pivot.Items.Add(new PivotItem { Header = "AI", Content = new ScrollViewer { Content = aiPanel, MaxHeight = 420 } });
            pivot.Items.Add(new PivotItem { Header = "About", Content = new ScrollViewer { Content = aboutPanel, MaxHeight = 420 } });

            var dlg = new ContentDialog { Title = "Settings", Content = pivot, CloseButtonText = "Done", XamlRoot = Content.XamlRoot };
            activeDlg = dlg;
            await dlg.ShowAsync();
            _aiSettingsRefreshUi = null;
            if (removeRequested && _activeUdid is not null)
            {
                await ConfirmAndRemoveBackupFolderAsync(_activeUdid);
                return;
            }
            _autoBackup = autoSw.IsOn;
            _includeVideos = vidSw.IsOn;
            _includeAae = aaeSw.IsOn;
            _pruneOrphanAae = pruneSw.IsOn;
            _datePrefix = dateSw.IsOn;
            _organizeByMonth = monthSw.IsOn;
            _allowWifi = wifiSw.IsOn;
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

    private void UpdateAiPromptBanner()
    {
        if (AiPromptBanner is not null)
        {
            var shouldShow = !_aiEnabled && !_aiPromptDismissed && !_aiDownloading
                && (_aiIndexedCount > 0 || _aiDbBytes > 0);
            AiPromptBanner.Visibility = shouldShow ? Visibility.Visible : Visibility.Collapsed;
            if (shouldShow)
            {
                if (AiPromptText is not null)
                {
                    AiPromptText.Text = _aiReady
                        ? $"This folder has an AI search index ({_aiIndexedCount} photos). Enable AI Search here?"
                        : $"This folder has an AI search index ({_aiIndexedCount} photos). Download ~165 MB models to enable AI Search?";
                }
                if (AiPromptAcceptBtn is not null)
                {
                    AiPromptAcceptBtn.Content = _aiReady ? "Enable AI Search" : "Enable & Download";
                }
            }
        }
        UpdateAiWorkBar();
        RefreshPeopleBar();
    }

    private void UpdateAiWorkBar()
    {
        if (AiWorkBar is null) return;
        var unindexed = Math.Max(0, _aiTotalCount - _aiIndexedCount)
            + (_aiVideosEnabled ? Math.Max(0, _aiVideoTotalCount - _aiVideoIndexedCount) : 0);
        if (_aiDownloading)
        {
            AiWorkBar.Visibility = Visibility.Visible;
            AiWorkLabel.Text = _aiDownloadDetail;
            AiWorkProgress.Visibility = Visibility.Visible;
            AiWorkProgress.Value = _aiDownloadProgress;
            AiWorkCopyBtn.Visibility = Visibility.Collapsed;
            AiWorkDismissBtn.Visibility = Visibility.Collapsed;
            AiWorkActionBtn.Visibility = Visibility.Collapsed;
        }
        else if (_aiIndexing)
        {
            AiWorkBar.Visibility = Visibility.Visible;
            var tot = Math.Max(1, _aiIndexTotal);
            AiWorkLabel.Text = $"Indexing AI: {_aiIndexDone} / {_aiIndexTotal}";
            AiWorkProgress.Visibility = Visibility.Visible;
            AiWorkProgress.Value = Math.Min(1.0, (double)_aiIndexDone / tot);
            AiWorkCopyBtn.Visibility = Visibility.Collapsed;
            AiWorkDismissBtn.Visibility = Visibility.Collapsed;
            AiWorkActionBtn.Visibility = Visibility.Visible;
            AiWorkActionBtn.Content = "Pause";
        }
        else if (!string.IsNullOrEmpty(_aiNoticeMessage))
        {
            AiWorkBar.Visibility = Visibility.Visible;
            AiWorkLabel.Text = _aiNoticeMessage;
            AiWorkProgress.Visibility = Visibility.Collapsed;
            AiWorkCopyBtn.Visibility = Visibility.Visible;
            AiWorkDismissBtn.Visibility = Visibility.Visible;
            AiWorkActionBtn.Visibility = Visibility.Collapsed;
        }
        else if (_aiEnabled && _aiReady && !_isDriveDisconnected && !_aiUnindexedDismissed && unindexed > 0 && _activeUdid is not null && !string.IsNullOrEmpty(_backupDir))
        {
            AiWorkBar.Visibility = Visibility.Visible;
            AiWorkLabel.Text = $"{unindexed} backed-up item(s) ready for AI indexing";
            AiWorkProgress.Visibility = Visibility.Collapsed;
            AiWorkCopyBtn.Visibility = Visibility.Collapsed;
            AiWorkDismissBtn.Visibility = Visibility.Visible;
            AiWorkActionBtn.Visibility = Visibility.Visible;
            AiWorkActionBtn.Content = "Index Now";
        }
        else
        {
            AiWorkBar.Visibility = Visibility.Collapsed;
        }
    }

    private static void CopyToClipboard(string? text)
    {
        if (string.IsNullOrWhiteSpace(text)) return;
        var pkg = new Windows.ApplicationModel.DataTransfer.DataPackage();
        pkg.SetText(text);
        Windows.ApplicationModel.DataTransfer.Clipboard.SetContent(pkg);
    }

    private void OnAiWorkCopyClick(object sender, RoutedEventArgs e) => CopyToClipboard(_aiNoticeMessage);

    private void OnStatusBannerCopyClick(object sender, RoutedEventArgs e)
    {
        var txt = string.IsNullOrWhiteSpace(StatusBanner.Title)
            ? StatusBanner.Message
            : $"{StatusBanner.Title}: {StatusBanner.Message}";
        CopyToClipboard(txt);
    }

    private void OnAiWorkDismissClick(object sender, RoutedEventArgs e)
    {
        if (!string.IsNullOrEmpty(_aiNoticeMessage))
            _aiNoticeMessage = null;
        else
            _aiUnindexedDismissed = true;
        UpdateAiWorkBar();
    }

    private void OnAiWorkActionClick(object sender, RoutedEventArgs e)
    {
        if (_activeUdid is null || string.IsNullOrEmpty(_backupDir)) return;
        EnsureWorkerStarted();
        if (_aiIndexing)
        {
            _aiIndexing = false;
            _worker?.Send(new { type = "ai_pause_index", udid = _activeUdid });
        }
        else
        {
            _aiIndexing = true;
            _aiUnindexedDismissed = false;
            _aiNoticeMessage = null;
            _worker?.Send(new { type = "ai_start_index", udid = _activeUdid, backup_dir = _backupDir, index_faces = _aiFacesEnabled, index_videos = _aiVideosEnabled, pack_id = _aiPackId });
        }
        UpdateAiWorkBar();
    }

    private void RefreshPeopleBar()
    {
        if (SectionSwitcher is null || PersonDetailBar is null) return;
        var hasPeople = _aiEnabled && _aiFacesEnabled && _aiPeople.Count > 0 && !string.IsNullOrEmpty(_backupDir);
        SectionSwitcher.Visibility = hasPeople ? Visibility.Visible : Visibility.Collapsed;
        if (!hasPeople && _activeSection == "people")
        {
            _activeSection = "photos";
        }
        if (SectionPhotosBtn is not null && SectionPeopleBtn is not null)
        {
            SectionPeopleBtn.Content = $"People ({_aiPeople.Count})";
            SectionPhotosBtn.Style = _activeSection == "photos" ? (Style)Application.Current.Resources["AccentButtonStyle"] : null;
            SectionPeopleBtn.Style = _activeSection == "people" ? (Style)Application.Current.Resources["AccentButtonStyle"] : null;
        }
        var inPersonDetail = hasPeople && _activeSection == "people" && _selectedPersonClusterId is not null;
        PersonDetailBar.Visibility = inPersonDetail ? Visibility.Visible : Visibility.Collapsed;
        if (inPersonDetail && _selectedPersonClusterId is long cid)
        {
            var p = _aiPeople.FirstOrDefault(x => x.ClusterId == cid);
            if (PersonDetailTitle is not null)
            {
                PersonDetailTitle.Text = p is null ? $"Person #{cid}" : $"{p.DisplayName} ({p.PhotoCount} photos)";
            }
            if (PersonDetailAvatar is not null)
            {
                PersonDetailAvatar.Source = p?.AvatarImage;
            }
            if (PersonMergeBtn is not null) PersonMergeBtn.Visibility = _aiPeople.Count > 1 ? Visibility.Visible : Visibility.Collapsed;
        }
    }

    private void RefreshPeopleGrid()
    {
        if (PeopleGrid is null) return;
        var q = (PeopleSearchBox?.Text ?? "").Trim();
        var showSingle = PeopleSinglePhotoCheck?.IsChecked == true;
        var shown = _aiPeople.Where(p =>
            (showSingle || p.PhotoCount >= 2 || !string.IsNullOrWhiteSpace(p.Name))
            && (string.IsNullOrEmpty(q) || p.DisplayName.Contains(q, StringComparison.OrdinalIgnoreCase))
        ).ToList();
        PeopleGrid.ItemsSource = shown;
        if (PeopleCountText is not null) PeopleCountText.Text = $"{shown.Count} of {_aiPeople.Count} shown";

        if (_activeUdid is not null && !string.IsNullOrEmpty(_backupDir))
        {
            var req = shown
                .Where(p => p.AvatarImage is null && !string.IsNullOrEmpty(p.CoverDest))
                .Take(120)
                .Select(p => new object[] { p.ClusterId, p.CoverDest!, p.CoverX, p.CoverY, p.CoverW, p.CoverH })
                .ToList();
            if (req.Count > 0)
            {
                EnsureWorkerStarted();
                _worker?.Send(new { type = "ai_generate_face_thumbs", udid = _activeUdid, backup_dir = _backupDir, items = req });
            }
        }
    }

    private void OnSectionPhotosClick(object sender, RoutedEventArgs e)
    {
        _activeSection = "photos";
        RefreshPlacesBox();
        UpdateFolderGateUI();
        RefreshViews();
    }

    private void OnSectionPeopleClick(object sender, RoutedEventArgs e)
    {
        _activeSection = "people";
        RefreshPlacesBox();
        UpdateFolderGateUI();
        if (_selectedPersonClusterId is null) RefreshPeopleGrid();
        else RefreshViews();
    }

    private void OnBackToPeopleClick(object sender, RoutedEventArgs e)
    {
        _loadingPersonClusterId = null;
        _selectedPersonClusterId = null;
        _personFilterPaths.Clear();
        UpdateFolderGateUI();
        RefreshPeopleGrid();
    }

    private void OnPeopleSearchChanged(object sender, TextChangedEventArgs e) => RefreshPeopleGrid();
    private void OnPeopleFilterToggle(object sender, RoutedEventArgs e) => RefreshPeopleGrid();

    private void OnPersonCardClick(object sender, ItemClickEventArgs e)
    {
        if (e.ClickedItem is not PersonCardView person || _activeUdid is null || string.IsNullOrEmpty(_backupDir)) return;
        _activeSection = "people";
        if (_personPathsCache.TryGetValue(person.ClusterId, out var cached))
        {
            _loadingPersonClusterId = null;
            _selectedPersonClusterId = person.ClusterId;
            _personFilterPaths.Clear();
            foreach (var s in cached) _personFilterPaths.Add(s);
            UpdateFolderGateUI();
            RefreshViews();
            return;
        }
        _loadingPersonClusterId = person.ClusterId;
        _worker?.Send(new { type = "ai_person_photos", udid = _activeUdid, backup_dir = _backupDir, cluster_id = person.ClusterId });
    }

    private async Task RenameClusterAsync(long cid)
    {
        if (_activeUdid is null || string.IsNullOrEmpty(_backupDir)) return;
        var current = _aiPeople.FirstOrDefault(p => p.ClusterId == cid)?.Name ?? "";
        var box = new TextBox { Text = current, PlaceholderText = "Enter name" };
        var dlg = new ContentDialog { Title = "Rename Person", Content = box, PrimaryButtonText = "Save", CloseButtonText = "Cancel", XamlRoot = Content.XamlRoot };
        if (await dlg.ShowAsync() == ContentDialogResult.Primary)
        {
            _worker?.Send(new { type = "ai_rename_person", udid = _activeUdid, backup_dir = _backupDir, cluster_id = cid, name = box.Text ?? "" });
        }
    }

    private async Task MergeClusterAsync(long srcCid)
    {
        if (_activeUdid is null || string.IsNullOrEmpty(_backupDir)) return;
        var others = _aiPeople.Where(p => p.ClusterId != srcCid).Take(200).ToList();
        if (others.Count == 0) return;
        var combo = new ComboBox { MinWidth = 220 };
        foreach (var o in others) combo.Items.Add($"{o.DisplayName} ({o.PhotoCount})");
        combo.SelectedIndex = 0;
        var dlg = new ContentDialog { Title = "Merge Into Person", Content = combo, PrimaryButtonText = "Merge", CloseButtonText = "Cancel", XamlRoot = Content.XamlRoot };
        if (await dlg.ShowAsync() == ContentDialogResult.Primary && combo.SelectedIndex >= 0)
        {
            var targetCid = others[combo.SelectedIndex].ClusterId;
            _personPathsCache.Remove(srcCid);
            _personPathsCache.Remove(targetCid);
            _loadingPersonClusterId = targetCid;
            _worker?.Send(new { type = "ai_merge_people", udid = _activeUdid, backup_dir = _backupDir, source_cluster_id = srcCid, target_cluster_id = targetCid });
            _worker?.Send(new { type = "ai_person_photos", udid = _activeUdid, backup_dir = _backupDir, cluster_id = targetCid });
        }
    }

    private void HideCluster(long cid)
    {
        if (_activeUdid is null || string.IsNullOrEmpty(_backupDir)) return;
        _personPathsCache.Remove(cid);
        if (_selectedPersonClusterId == cid)
        {
            _loadingPersonClusterId = null;
            _selectedPersonClusterId = null;
            _personFilterPaths.Clear();
        }
        _worker?.Send(new { type = "ai_hide_person", udid = _activeUdid, backup_dir = _backupDir, cluster_id = cid, hidden = true });
        UpdateFolderGateUI();
        RefreshPeopleGrid();
    }

    private async void OnRenamePersonClick(object sender, RoutedEventArgs e)
    {
        if (_selectedPersonClusterId is long cid) await RenameClusterAsync(cid);
    }

    private async void OnMergePersonClick(object sender, RoutedEventArgs e)
    {
        if (_selectedPersonClusterId is long cid) await MergeClusterAsync(cid);
    }

    private void OnHidePersonClick(object sender, RoutedEventArgs e)
    {
        if (_selectedPersonClusterId is long cid) HideCluster(cid);
    }

    private async void OnPersonFlyoutRenameClick(object sender, RoutedEventArgs e)
    {
        if (sender is MenuFlyoutItem { Tag: long cid }) await RenameClusterAsync(cid);
    }

    private async void OnPersonFlyoutMergeClick(object sender, RoutedEventArgs e)
    {
        if (sender is MenuFlyoutItem { Tag: long cid }) await MergeClusterAsync(cid);
    }

    private void OnPersonFlyoutHideClick(object sender, RoutedEventArgs e)
    {
        if (sender is MenuFlyoutItem { Tag: long cid }) HideCluster(cid);
    }

    private List<string> ActivePersonSelectedPaths()
    {
        var listControl = LayoutToggle.IsChecked == true ? (ListViewBase)PhotoTable : PhotoGrid;
        var paths = listControl.SelectedItems.OfType<MediaItemView>().Select(m => m.RemotePath).ToList();
        if (paths.Count == 0 && _selectedItem is not null) paths.Add(_selectedItem.RemotePath);
        return paths;
    }

    private void UnassignPaths(List<string> paths)
    {
        if (_selectedPersonClusterId is not long cid || paths.Count == 0 || _activeUdid is null || string.IsNullOrEmpty(_backupDir)) return;
        _personPathsCache.Remove(cid);
        foreach (var p in paths) _personFilterPaths.Remove(p);
        _worker?.Send(new { type = "ai_unassign_face", udid = _activeUdid, backup_dir = _backupDir, cluster_id = cid, remote_paths = paths });
        RefreshViews();
    }

    private async Task ReassignPathsAsync(List<string> paths)
    {
        if (_selectedPersonClusterId is not long srcCid || paths.Count == 0 || _activeUdid is null || string.IsNullOrEmpty(_backupDir)) return;
        var others = _aiPeople.Where(p => p.ClusterId != srcCid).Take(200).ToList();
        if (others.Count == 0) return;
        var combo = new ComboBox { MinWidth = 220 };
        foreach (var o in others) combo.Items.Add($"{o.DisplayName} ({o.PhotoCount})");
        combo.SelectedIndex = 0;
        var dlg = new ContentDialog { Title = $"Move {paths.Count} Photo(s) To", Content = combo, PrimaryButtonText = "Move", CloseButtonText = "Cancel", XamlRoot = Content.XamlRoot };
        if (await dlg.ShowAsync() == ContentDialogResult.Primary && combo.SelectedIndex >= 0)
        {
            var dstCid = others[combo.SelectedIndex].ClusterId;
            _personPathsCache.Remove(srcCid);
            _personPathsCache.Remove(dstCid);
            foreach (var p in paths) _personFilterPaths.Remove(p);
            _worker?.Send(new { type = "ai_reassign_face", udid = _activeUdid, backup_dir = _backupDir, source_cluster_id = srcCid, target_cluster_id = dstCid, remote_paths = paths });
            RefreshViews();
        }
    }

    private async void OnTileMovePersonClick(object sender, RoutedEventArgs e)
    {
        if (_activeSection != "people" || _selectedPersonClusterId is null) return;
        if (sender is MenuFlyoutItem { Tag: string rp })
        {
            var picked = ActivePersonSelectedPaths();
            if (!picked.Contains(rp)) picked = new List<string> { rp };
            await ReassignPathsAsync(picked);
        }
    }

    private void OnTileNotPersonClick(object sender, RoutedEventArgs e)
    {
        if (_activeSection != "people" || _selectedPersonClusterId is null) return;
        if (sender is MenuFlyoutItem { Tag: string rp })
        {
            var picked = ActivePersonSelectedPaths();
            if (!picked.Contains(rp)) picked = new List<string> { rp };
            UnassignPaths(picked);
        }
    }

    private async void OnMoveSelectedPersonClick(object sender, RoutedEventArgs e) => await ReassignPathsAsync(ActivePersonSelectedPaths());
    private void OnUnassignSelectedPersonClick(object sender, RoutedEventArgs e) => UnassignPaths(ActivePersonSelectedPaths());
    private async void OnInspMovePersonClick(object sender, RoutedEventArgs e)
    {
        if (_selectedItem is not null) await ReassignPathsAsync(new List<string> { _selectedItem.RemotePath });
    }
    private void OnInspNotPersonClick(object sender, RoutedEventArgs e)
    {
        if (_selectedItem is not null) UnassignPaths(new List<string> { _selectedItem.RemotePath });
    }

    private void OnAiPromptAcceptClick(object sender, RoutedEventArgs e)
    {
        _aiEnabled = true;
        _aiPromptDismissed = false;
        SaveConfigs();
        EnsureWorkerStarted();
        if (!_aiReady)
        {
            _aiDownloading = true;
            _aiDownloadDetail = "Starting download...";
            _worker?.Send(new { type = "ai_download_models", udid = _activeUdid ?? "global", backup_dir = _backupDir });
        }
        UpdateAiPromptBanner();
    }

    private void OnAiPromptDismissClick(object sender, RoutedEventArgs e)
    {
        _aiPromptDismissed = true;
        SaveConfigs();
        UpdateAiPromptBanner();
    }

    private void OnScanClick(object sender, RoutedEventArgs e)
    {
        if (_activeUdid is null || _backupDir is null) return;
        _isDriveDisconnected = false;
        EnsureWorkerStarted();
        _worker?.Send(new { type = "scan", udid = _activeUdid, backup_dir = _backupDir, include_videos = _includeVideos, include_aae = _includeAae });
        _worker?.Send(new { type = "ai_status", udid = _activeUdid, backup_dir = _backupDir });
        _worker?.Send(new { type = "ai_list_people", udid = _activeUdid, backup_dir = _backupDir });
        _worker?.Send(new { type = "index_places", udid = _activeUdid, backup_dir = _backupDir });
    }

    private void UpdateRetryFailedButton()
    {
        var failedCount = _items.Count(i => i.Status == "failed");
        RetryFailedBtn.Visibility = failedCount > 0 && !_isRunning ? Visibility.Visible : Visibility.Collapsed;
        if (failedCount > 0) RetryFailedBtn.Content = $"Retry Failed ({failedCount})";
    }

    private void OnRetryFailedClick(object sender, RoutedEventArgs e)
    {
        var failed = _items.Where(i => i.Status == "failed").Select(i => i.RemotePath).ToArray();
        if (_activeUdid is null || _backupDir is null || failed.Length == 0) return;
        _lastRunFailedPaths.Clear();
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
            only_remote_paths = failed,
            date_prefix = _datePrefix,
            organize_by_month = _organizeByMonth
        });
    }

    private async void OnFreePhoneSpaceClick(object sender, RoutedEventArgs e)
    {
        if (_activeUdid is null || _backupDir is null) return;
        var targets = _items.Where(i => i.Status == "backed_up" && !i.Name.EndsWith(".aae", StringComparison.OrdinalIgnoreCase)).ToList();
        if (targets.Count == 0) return;
        var totalMb = targets.Sum(i => (double)i.Size) / (1024 * 1024);
        var confirm = new ContentDialog
        {
            Title = $"Free space on {ActiveDeviceName()}?",
            Content = $"Verify local BLAKE3 hashes for {targets.Count} backed-up items ({totalMb:F1} MB), then delete originals from your device? Local backups stay untouched.",
            PrimaryButtonText = "Free Space",
            CloseButtonText = "Cancel",
            DefaultButton = ContentDialogButton.Close,
            XamlRoot = Content.XamlRoot
        };
        if (await confirm.ShowAsync() == ContentDialogResult.Primary)
        {
            SetRunning(true, verifying: false);
            _worker?.Send(new
            {
                type = "delete_from_device",
                udid = _activeUdid,
                backup_dir = _backupDir,
                remote_paths = targets.Select(i => i.RemotePath).ToArray()
            });
        }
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
            date_prefix = _datePrefix,
            organize_by_month = _organizeByMonth
        });
    }

    private void OnBackupClick(object sender, RoutedEventArgs e)
    {
        if (_isRunning)
        {
            if (_isCancelling) return;
            _isCancelling = true;
            BackupBtn.IsEnabled = false;
            BackupBtnLabel.Text = "Pausing...";
            StatusText.Text = "Pausing...";
            _worker?.Send(new { type = "cancel" });
            return;
        }
        if (_activeUdid is null || _backupDir is null) return;
        _isPaused = false;
        _lastRunFailedPaths.Clear();
        _completedBytes = 0;
        _transferWatch.Restart();
        SetRunning(true, verifying: false);
        _worker?.Send(new { type = "start_backup", udid = _activeUdid, backup_dir = _backupDir, include_videos = _includeVideos, include_aae = _includeAae, date_prefix = _datePrefix, organize_by_month = _organizeByMonth });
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
        await ConfirmAndImportAsync(folder.Path, folder.Name);
    }

    private async void OnImportZipClick(object sender, RoutedEventArgs e)
    {
        if (_activeUdid is null || _backupDir is null) return;
        var picker = new FileOpenPicker();
        picker.FileTypeFilter.Add(".zip");
        InitializeWithWindow.Initialize(picker, WindowNative.GetWindowHandle(this));
        var zipFile = await picker.PickSingleFileAsync();
        if (zipFile is null) return;
        await ConfirmAndImportAsync(zipFile.Path, zipFile.Name);
    }

    private async Task ConfirmAndImportAsync(string sourcePath, string label)
    {
        var confirm = new ContentDialog
        {
            Title = "Keep or delete imported source after verification?",
            Content = $"If you choose Delete Verified Originals, loose media files are deleted after BLAKE3 verification, and each .zip archive (including \"{label}\") is deleted only if 100% of its media passes with 0 failures and no non-media files inside.",
            PrimaryButtonText = "Keep Source Files",
            SecondaryButtonText = "Delete Verified Originals",
            CloseButtonText = "Cancel",
            DefaultButton = ContentDialogButton.Primary,
            XamlRoot = Content.XamlRoot,
        };
        var res = await confirm.ShowAsync();
        if (res == ContentDialogResult.None) return;
        StartImportPath(sourcePath, deleteSource: res == ContentDialogResult.Secondary);
    }

    private async void OnAddExistingFolderClick(object sender, RoutedEventArgs e)
    {
        var picker = new FolderPicker();
        picker.FileTypeFilter.Add("*");
        InitializeWithWindow.Initialize(picker, WindowNative.GetWindowHandle(this));
        var folder = await picker.PickSingleFolderAsync();
        if (folder is null) return;

        var newUdidFile = Path.Combine(folder.Path, ".uphotobackup", "udid");
        var legacyUdidFile = Path.Combine(folder.Path, ".iphone-backup", "udid");
        var udidFile = File.Exists(newUdidFile) ? newUdidFile : legacyUdidFile;
        if (!File.Exists(udidFile))
        {
            StatusBanner.Severity = InfoBarSeverity.Error;
            StatusBanner.Title = "Not an Existing Backup Folder";
            StatusBanner.Message = "Selected folder does not contain .uphotobackup/udid. Plug in a device and click Choose Backup Folder instead.";
            StatusBanner.IsOpen = true;
            return;
        }
        var udid = (await File.ReadAllTextAsync(udidFile)).Trim();
        if (string.IsNullOrEmpty(udid) || udid.Contains('/') || udid.Contains('\\'))
        {
            StatusBanner.Severity = InfoBarSeverity.Error;
            StatusBanner.Title = "Invalid Backup Index";
            StatusBanner.Message = "Invalid UDID inside .uphotobackup/udid.";
            StatusBanner.IsOpen = true;
            return;
        }

        var live = _devices.FirstOrDefault(d => d.udid == udid);
        var isAnd = udid.StartsWith("android:", StringComparison.Ordinal);
        if (!_configs.TryGetValue(udid, out var cfg))
        {
            cfg = new DeviceConfigModel();
        }
        cfg.backup_dir = folder.Path;
        cfg.device_name = live?.name ?? (string.IsNullOrEmpty(cfg.device_name) ? folder.Name : cfg.device_name);
        cfg.device_class = live?.device_class ?? (string.IsNullOrEmpty(cfg.device_class) ? (isAnd ? "Android" : "iPhone") : cfg.device_class);
        cfg.platform = live?.platform ?? (string.IsNullOrEmpty(cfg.platform) ? (isAnd ? "android" : "ios") : cfg.platform);
        _configs[udid] = cfg;
        try { File.WriteAllText(_configPath, JsonSerializer.Serialize(_configs)); } catch { }

        if (live is null)
        {
            var next = new List<ConnectedDevice>(_devices)
            {
                new ConnectedDevice
                {
                    udid = udid,
                    device_id = 0,
                    name = cfg.device_name!,
                    device_class = cfg.device_class!,
                    connection = "offline",
                    platform = cfg.platform!,
                }
            };
            ApplyDeviceListToNav(next, forceRefresh: true);
        }

        _activeUdid = udid;
        Title = $"{cfg.device_name} - Universal PhotoBackup";
        ApplyConfig(udid);
        if (_worker is null)
        {
            _worker = new WorkerClient(_workerPath);
            _worker.OnEvent += doc =>
            {
                var root = doc.RootElement.Clone();
                var type = root.GetProperty("type").GetString();
                DispatcherQueue.TryEnqueue(() => HandleWorkerEvent(type, root));
            };
        }
        OnScanClick(this, new RoutedEventArgs());
    }

    private async Task ConfirmAndRemoveBackupFolderAsync(string udid)
    {
        var confirm = new ContentDialog
        {
            Title = "Remove Backup Folder from List?",
            Content = "Removes this folder from the list only. Your files stay on disk and you can add it back anytime.",
            PrimaryButtonText = "Remove from List",
            CloseButtonText = "Cancel",
            DefaultButton = ContentDialogButton.Close,
            XamlRoot = Content.XamlRoot,
        };
        if (await confirm.ShowAsync() != ContentDialogResult.Primary) return;

        _configs.Remove(udid);
        try { File.WriteAllText(_configPath, JsonSerializer.Serialize(_configs)); } catch { }

        var dev = _devices.FirstOrDefault(d => d.udid == udid);
        if (dev is not null && string.Equals(dev.connection, "offline", StringComparison.OrdinalIgnoreCase))
        {
            var next = _devices.Where(d => d.udid != udid).ToList();
            if (_activeUdid == udid)
            {
                _activeUdid = next.FirstOrDefault()?.udid;
                _items.Clear();
                _filtered.Clear();
                _selectedItem = null;
                InspectorSplit.IsPaneOpen = false;
                if (_activeUdid is not null)
                {
                    Title = $"{next[0].name} - Universal PhotoBackup";
                    ApplyConfig(_activeUdid);
                    OnScanClick(this, new RoutedEventArgs());
                }
                else
                {
                    Title = "Universal PhotoBackup";
        StatusBanner.RegisterPropertyChangedCallback(InfoBar.SeverityProperty, (_, _) =>
        {
            if (StatusBannerCopyBtn is not null)
            {
                StatusBannerCopyBtn.Visibility = (StatusBanner.Severity is InfoBarSeverity.Error or InfoBarSeverity.Warning)
                    ? Visibility.Visible
                    : Visibility.Collapsed;
            }
        });
                    _backupDir = null;
                    UpdateFolderGateUI();
                }
            }
            ApplyDeviceListToNav(next, forceRefresh: true);
        }
        else if (_activeUdid == udid)
        {
            _backupDir = null;
            _items.Clear();
            _filtered.Clear();
            _selectedItem = null;
            InspectorSplit.IsPaneOpen = false;
            UpdateFolderGateUI();
        }
        StatusBanner.Severity = InfoBarSeverity.Informational;
        StatusBanner.Title = "Removed from List";
        StatusBanner.Message = "Folder unlinked from UI. All files on disk remain untouched.";
        StatusBanner.IsOpen = true;
    }

    private void StartImportPath(string sourcePath, bool deleteSource = false)
    {
        if (_activeUdid is null || _backupDir is null) return;
        _isPaused = false;
        _transferWatch.Restart();
        SetRunning(true, verifying: false, importing: true);
        BackupProgress.Value = 0.01;
        ProgressText.Text = "1%";
        var name = Path.GetFileName(sourcePath);
        StatusText.Text = $"Scanning {name}...";
        StatusBanner.Severity = InfoBarSeverity.Informational;
        StatusBanner.Title = "Scanning";
        StatusBanner.Message = $"Scanning {name}...";
        StatusBanner.IsOpen = true;
        _worker?.Send(new { type = "import_folder", udid = _activeUdid, backup_dir = _backupDir, source_dir = sourcePath, include_videos = _includeVideos, include_aae = _includeAae, date_prefix = _datePrefix, organize_by_month = _organizeByMonth, delete_source = deleteSource });
    }
}
