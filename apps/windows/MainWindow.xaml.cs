using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media.Imaging;
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Text.Json;
using Windows.Storage.Pickers;
using WinRT.Interop;

namespace iPhoneRawBackup;

public sealed partial class MainWindow : Window
{
    private record MediaItem(string RemotePath, string Name, string Type, ulong Size, string Status, string? LocalPath);

    private readonly string _workerPath;
    private WorkerClient? _worker;
    private string? _activeUdid;
    private string? _backupDir;
    private bool _autoBackup;
    private bool _includeVideos = true;
    private bool _includeAae;
    private bool _pruneOrphanAae = true;
    private readonly List<MediaItem> _items = new();
    private List<MediaItem> _filtered = new();
    private MediaItem? _selectedItem;

    public MainWindow()
    {
        InitializeComponent();
        Title = "Universal PhotoBackup";
        _workerPath = Path.Combine(AppContext.BaseDirectory, "backup-worker.exe");
        LoadDevices();
    }

    private void LoadDevices()
    {
        NavView.MenuItems.Clear();
        foreach (var dev in WorkerClient.ListDevices(_workerPath))
        {
            NavView.MenuItems.Add(new NavigationViewItem
            {
                Content = dev.name,
                Icon = new SymbolIcon(Symbol.CellPhone),
                Tag = dev.udid,
            });
            _activeUdid ??= dev.udid;
        }
        if (_activeUdid is not null)
        {
            _worker = new WorkerClient(_workerPath);
            _worker.OnEvent += doc =>
            {
                var root = doc.RootElement;
                var type = root.GetProperty("type").GetString();
                DispatcherQueue.TryEnqueue(() => HandleWorkerEvent(type, root));
            };
        }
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
                var status = it.GetProperty("status").GetString() ?? "";
                string? localPath = it.TryGetProperty("local_path", out var lp) && lp.ValueKind == JsonValueKind.String
                    ? lp.GetString()
                    : null;
                _items.Add(new MediaItem(remotePath, name, ext, size, status, localPath));
            }
            StatusText.Text = $"{root.GetProperty("total_files").GetInt32()} items • {root.GetProperty("pending_files").GetInt32()} pending";
            RefreshViews();
        }
        else if (type == "backup_complete" || type == "verify_complete" || type == "import_complete")
        {
            BackupProgress.Visibility = Visibility.Collapsed;
            StatusBanner.Severity = InfoBarSeverity.Success;
            StatusBanner.Title = "Complete";
            StatusBanner.Message = $"Finished: {type}";
            StatusBanner.IsOpen = true;
            OnScanClick(this, new RoutedEventArgs());
        }
        else if (type == "error")
        {
            BackupProgress.Visibility = Visibility.Collapsed;
            StatusBanner.Severity = InfoBarSeverity.Error;
            StatusBanner.Title = "Error";
            StatusBanner.Message = root.GetProperty("message").GetString() ?? "Unknown error";
            StatusBanner.IsOpen = true;
        }
    }

    private void RefreshViews()
    {
        var filterIdx = FilterBox.SelectedIndex;
        _filtered = _items.Where(i => filterIdx switch
        {
            1 => i.Status == "pending",
            2 => i.Status == "backed_up",
            3 => i.Status == "archived",
            _ => true
        }).ToList();

        PhotoGrid.ItemsSource = _filtered.Select(i => $"{i.Name}\n{i.Status}").ToList();
        PhotoTable.ItemsSource = _filtered.Select(i => $"{i.Name,-24} | {i.Type,-5} | {i.Size,10} B | {i.Status}").ToList();
    }

    private void OnFilterChanged(object sender, SelectionChangedEventArgs e) => RefreshViews();

    private void OnPhotoSelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        var idx = LayoutToggle.IsChecked == true ? PhotoTable.SelectedIndex : PhotoGrid.SelectedIndex;
        if (idx >= 0 && idx < _filtered.Count)
        {
            _selectedItem = _filtered[idx];
            InspName.Text = _selectedItem.Name;
            InspMeta.Text = $"{_selectedItem.Type} • {_selectedItem.Size} bytes • {_selectedItem.Status}";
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
        PhotoGrid.Visibility = isTable ? Visibility.Collapsed : Visibility.Visible;
        PhotoTable.Visibility = isTable ? Visibility.Visible : Visibility.Collapsed;
        LayoutToggle.Label = isTable ? "Grid View" : "Table View";
    }

    private void OnRevealClick(object sender, RoutedEventArgs e)
    {
        if (_selectedItem?.LocalPath is { Length: > 0 } path && File.Exists(path))
        {
            Process.Start("explorer.exe", $"/select,\"{path}\"");
        }
    }

    private async void OnDeleteClick(object sender, RoutedEventArgs e)
    {
        if (_selectedItem is null || _activeUdid is null || _backupDir is null) return;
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
                type = "delete_photo",
                udid = _activeUdid,
                backup_dir = _backupDir,
                remote_path = _selectedItem.RemotePath,
                prune_aae = _pruneOrphanAae
            });
            InspectorSplit.IsPaneOpen = false;
        }
    }

    private async void OnNavItemInvoked(NavigationView sender, NavigationViewItemInvokedEventArgs args)
    {
        if (args.IsSettingsInvoked)
        {
            var autoSw = new ToggleSwitch { Header = "Auto-Backup on USB Connect", IsOn = _autoBackup };
            var vidSw = new ToggleSwitch { Header = "Include Videos (.MOV / .MP4)", IsOn = _includeVideos };
            var aaeSw = new ToggleSwitch { Header = "Include .AAE Edit Sidecars", IsOn = _includeAae };
            var pruneSw = new ToggleSwitch { Header = "Auto-Prune Orphan .AAE Files", IsOn = _pruneOrphanAae };
            var folderBtn = new Button { Content = string.IsNullOrEmpty(_backupDir) ? "Choose Locked Folder..." : _backupDir };
            folderBtn.Click += async (_, _) =>
            {
                var picker = new FolderPicker();
                picker.FileTypeFilter.Add("*");
                InitializeWithWindow.Initialize(picker, WindowNative.GetWindowHandle(this));
                var folder = await picker.PickSingleFolderAsync();
                if (folder is not null)
                {
                    _backupDir = folder.Path;
                    folderBtn.Content = _backupDir;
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
                aboutRow.Children.Add(new Image
                {
                    Source = new SvgImageSource(new Uri(iconPath)),
                    Width = 48,
                    Height = 48
                });
            }
            var aboutText = new StackPanel { VerticalAlignment = VerticalAlignment.Center };
            aboutText.Children.Add(new TextBlock { Text = "Universal PhotoBackup", Style = Application.Current.Resources["BodyStrongTextBlockStyle"] as Style });
            aboutText.Children.Add(new TextBlock { Text = "Version 0.1.0 • Rust + idevice AFC + BLAKE3", Style = Application.Current.Resources["CaptionTextBlockStyle"] as Style });
            aboutRow.Children.Add(aboutText);

            var panel = new StackPanel { Spacing = 8 };
            panel.Children.Add(folderBtn);
            panel.Children.Add(autoSw);
            panel.Children.Add(vidSw);
            panel.Children.Add(aaeSw);
            panel.Children.Add(pruneSw);
            panel.Children.Add(tipBanner);
            panel.Children.Add(aboutRow);

            var dlg = new ContentDialog
            {
                Title = "Settings",
                Content = panel,
                CloseButtonText = "Done",
                XamlRoot = Content.XamlRoot
            };
            await dlg.ShowAsync();
            _autoBackup = autoSw.IsOn;
            _includeVideos = vidSw.IsOn;
            _includeAae = aaeSw.IsOn;
            _pruneOrphanAae = pruneSw.IsOn;
            OnScanClick(this, new RoutedEventArgs());
        }
        else if (args.InvokedItemContainer?.Tag is string udid)
        {
            _activeUdid = udid;
            OnScanClick(this, new RoutedEventArgs());
        }
    }

    private void OnScanClick(object sender, RoutedEventArgs e)
    {
        if (_activeUdid is null || _backupDir is null) return;
        _worker?.Send(new { type = "scan", udid = _activeUdid, backup_dir = _backupDir, include_videos = _includeVideos, include_aae = _includeAae });
    }

    private void OnBackupClick(object sender, RoutedEventArgs e)
    {
        if (_activeUdid is null || _backupDir is null) return;
        BackupProgress.Visibility = Visibility.Visible;
        _worker?.Send(new { type = "start_backup", udid = _activeUdid, backup_dir = _backupDir, include_videos = _includeVideos, include_aae = _includeAae });
    }

    private void OnVerifyClick(object sender, RoutedEventArgs e)
    {
        if (_activeUdid is null || _backupDir is null) return;
        BackupProgress.Visibility = Visibility.Visible;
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
        BackupProgress.Visibility = Visibility.Visible;
        _worker?.Send(new { type = "import_folder", udid = _activeUdid, backup_dir = _backupDir, source_dir = folder.Path, include_videos = _includeVideos, include_aae = _includeAae });
    }
}
