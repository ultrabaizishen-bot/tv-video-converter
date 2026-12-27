# TVVideo.ps1 —— 电视播放转码器（图形界面）
# 把 4K 影片一键转成老电视能播的 1080p MP4，或只压缩体积。

param([switch]$SelfTest)

Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
[System.Windows.Forms.Application]::EnableVisualStyles()

$script:Root = $PSScriptRoot
. (Join-Path $script:Root 'TVVideo.Core.ps1')

$VideoExt = @('.mp4', '.mkv', '.avi', '.mov', '.ts', '.m2ts', '.m4v', '.wmv', '.flv', '.rmvb', '.webm', '.mpg', '.mpeg')

# ---------------- 窗体 ----------------
$form = New-Object System.Windows.Forms.Form
$form.Text = '电视播放转码器  v1.0'
$form.Size = New-Object System.Drawing.Size(800, 720)
$form.StartPosition = 'CenterScreen'
$form.AllowDrop = $true
$form.Font = New-Object System.Drawing.Font('Microsoft YaHei UI', 9)
$form.MaximizeBox = $false

$lblTitle = New-Object System.Windows.Forms.Label
$lblTitle.Text = '把视频或文件夹拖进来，选择规格后点「开始转换」'
$lblTitle.Location = New-Object System.Drawing.Point(12, 12)
$lblTitle.Size = New-Object System.Drawing.Size(760, 22)
$form.Controls.Add($lblTitle)

$lstFiles = New-Object System.Windows.Forms.ListBox
$lstFiles.Location = New-Object System.Drawing.Point(12, 40)
$lstFiles.Size = New-Object System.Drawing.Size(520, 170)
$lstFiles.HorizontalScrollbar = $true
$lstFiles.AllowDrop = $true
$form.Controls.Add($lstFiles)

$btnAddFiles = New-Object System.Windows.Forms.Button
$btnAddFiles.Text = '添加文件…'
$btnAddFiles.Location = New-Object System.Drawing.Point(544, 40)
$btnAddFiles.Size = New-Object System.Drawing.Size(228, 32)
$form.Controls.Add($btnAddFiles)

$btnAddFolder = New-Object System.Windows.Forms.Button
$btnAddFolder.Text = '添加文件夹…'
$btnAddFolder.Location = New-Object System.Drawing.Point(544, 78)
$btnAddFolder.Size = New-Object System.Drawing.Size(228, 32)
$form.Controls.Add($btnAddFolder)

$btnClear = New-Object System.Windows.Forms.Button
$btnClear.Text = '清空列表'
$btnClear.Location = New-Object System.Drawing.Point(544, 116)
$btnClear.Size = New-Object System.Drawing.Size(228, 32)
$form.Controls.Add($btnClear)

$lblCount = New-Object System.Windows.Forms.Label
$lblCount.Text = '共 0 个文件'
$lblCount.Location = New-Object System.Drawing.Point(544, 156)
$lblCount.Size = New-Object System.Drawing.Size(228, 20)
$form.Controls.Add($lblCount)

$grpOpt = New-Object System.Windows.Forms.GroupBox
$grpOpt.Text = '输出设置'
$grpOpt.Location = New-Object System.Drawing.Point(12, 218)
$grpOpt.Size = New-Object System.Drawing.Size(760, 176)
$form.Controls.Add($grpOpt)

$lblMode = New-Object System.Windows.Forms.Label
$lblMode.Text = '输出规格'
$lblMode.Location = New-Object System.Drawing.Point(14, 28)
$lblMode.Size = New-Object System.Drawing.Size(70, 20)
$grpOpt.Controls.Add($lblMode)

$cbMode = New-Object System.Windows.Forms.ComboBox
$cbMode.DropDownStyle = 'DropDownList'
$cbMode.Location = New-Object System.Drawing.Point(90, 25)
$cbMode.Size = New-Object System.Drawing.Size(250, 24)
foreach ($key in $script:TvModes.Keys) { [void]$cbMode.Items.Add($script:TvModes[$key].Label) }
$cbMode.SelectedIndex = 0
$grpOpt.Controls.Add($cbMode)

$lblMax = New-Object System.Windows.Forms.Label
$lblMax.Text = '体积上限'
$lblMax.Location = New-Object System.Drawing.Point(372, 28)
$lblMax.Size = New-Object System.Drawing.Size(70, 20)
$grpOpt.Controls.Add($lblMax)

$numMax = New-Object System.Windows.Forms.NumericUpDown
$numMax.Location = New-Object System.Drawing.Point(446, 25)
$numMax.Size = New-Object System.Drawing.Size(90, 24)
$numMax.Maximum = 100000
$numMax.Increment = 100
$numMax.Value = 0
$grpOpt.Controls.Add($numMax)

$lblMaxUnit = New-Object System.Windows.Forms.Label
$lblMaxUnit.Text = 'MB（0 = 不限制）'
$lblMaxUnit.Location = New-Object System.Drawing.Point(542, 28)
$lblMaxUnit.Size = New-Object System.Drawing.Size(140, 20)
$grpOpt.Controls.Add($lblMaxUnit)

$lblOut = New-Object System.Windows.Forms.Label
$lblOut.Text = '输出目录'
$lblOut.Location = New-Object System.Drawing.Point(14, 66)
$lblOut.Size = New-Object System.Drawing.Size(70, 20)
$grpOpt.Controls.Add($lblOut)

$tbOut = New-Object System.Windows.Forms.TextBox
$tbOut.Location = New-Object System.Drawing.Point(90, 63)
$tbOut.Size = New-Object System.Drawing.Size(530, 24)
$tbOut.Text = ''
$grpOpt.Controls.Add($tbOut)

$btnOut = New-Object System.Windows.Forms.Button
$btnOut.Text = '浏览…'
$btnOut.Location = New-Object System.Drawing.Point(628, 62)
$btnOut.Size = New-Object System.Drawing.Size(116, 26)
$grpOpt.Controls.Add($btnOut)

$chkHw = New-Object System.Windows.Forms.CheckBox
$chkHw.Text = '硬件加速（快很多，画质略降）'
$chkHw.Location = New-Object System.Drawing.Point(90, 100)
$chkHw.Size = New-Object System.Drawing.Size(250, 22)
$grpOpt.Controls.Add($chkHw)

$chkSubs = New-Object System.Windows.Forms.CheckBox
$chkSubs.Text = '把内嵌字幕烧进画面'
$chkSubs.Location = New-Object System.Drawing.Point(350, 100)
$chkSubs.Size = New-Object System.Drawing.Size(200, 22)
$grpOpt.Controls.Add($chkSubs)

$chkCopy = New-Object System.Windows.Forms.CheckBox
$chkCopy.Text = '完成后复制到'
$chkCopy.Location = New-Object System.Drawing.Point(90, 136)
$chkCopy.Size = New-Object System.Drawing.Size(110, 22)
$grpOpt.Controls.Add($chkCopy)

$cbDrive = New-Object System.Windows.Forms.ComboBox
$cbDrive.DropDownStyle = 'DropDownList'
$cbDrive.Location = New-Object System.Drawing.Point(204, 134)
$cbDrive.Size = New-Object System.Drawing.Size(180, 24)
$grpOpt.Controls.Add($cbDrive)

$lblOutHint = New-Object System.Windows.Forms.Label
$lblOutHint.Text = '输出目录留空 = 与源文件同目录'
$lblOutHint.Location = New-Object System.Drawing.Point(400, 138)
$lblOutHint.Size = New-Object System.Drawing.Size(280, 20)
$grpOpt.Controls.Add($lblOutHint)

$pb = New-Object System.Windows.Forms.ProgressBar
$pb.Location = New-Object System.Drawing.Point(12, 406)
$pb.Size = New-Object System.Drawing.Size(760, 22)
$pb.Minimum = 0
$pb.Maximum = 100
$form.Controls.Add($pb)

$lblStatus = New-Object System.Windows.Forms.Label
$lblStatus.Text = '就绪'
$lblStatus.Location = New-Object System.Drawing.Point(12, 434)
$lblStatus.Size = New-Object System.Drawing.Size(760, 20)
$form.Controls.Add($lblStatus)

$rtbLog = New-Object System.Windows.Forms.RichTextBox
$rtbLog.Location = New-Object System.Drawing.Point(12, 460)
$rtbLog.Size = New-Object System.Drawing.Size(760, 150)
$rtbLog.ReadOnly = $true
$rtbLog.BackColor = [System.Drawing.Color]::White
$rtbLog.Font = New-Object System.Drawing.Font('Consolas', 9)
$form.Controls.Add($rtbLog)

$btnStart = New-Object System.Windows.Forms.Button
$btnStart.Text = '开始转换'
$btnStart.Location = New-Object System.Drawing.Point(12, 620)
$btnStart.Size = New-Object System.Drawing.Size(160, 38)
$form.Controls.Add($btnStart)

$btnStop = New-Object System.Windows.Forms.Button
$btnStop.Text = '停止'
$btnStop.Location = New-Object System.Drawing.Point(184, 620)
$btnStop.Size = New-Object System.Drawing.Size(100, 38)
$btnStop.Enabled = $false
$form.Controls.Add($btnStop)

$btnOpenOut = New-Object System.Windows.Forms.Button
$btnOpenOut.Text = '打开输出目录'
$btnOpenOut.Location = New-Object System.Drawing.Point(296, 620)
$btnOpenOut.Size = New-Object System.Drawing.Size(140, 38)
$form.Controls.Add($btnOpenOut)

$lblVer = New-Object System.Windows.Forms.Label
$lblVer.Text = '依赖 ffmpeg / ffprobe（本目录或系统 PATH）'
$lblVer.Location = New-Object System.Drawing.Point(452, 632)
$lblVer.Size = New-Object System.Drawing.Size(320, 20)
$lblVer.ForeColor = [System.Drawing.Color]::Gray
$form.Controls.Add($lblVer)

# ---------------- 状态 ----------------
$script:Jobs = New-Object System.Collections.ArrayList
$script:State = @{}
$script:State['index'] = 0
$script:State['pct'] = 0.0
$script:State['total'] = 0
$script:State['currentName'] = ''
$script:State['running'] = $false
$script:State['stop'] = $false
$script:State['finished'] = $false
$script:State['process'] = $null
$script:State['success'] = 0
$script:State['fail'] = 0
$script:State['message'] = ''
$script:State['results'] = [System.Collections.ArrayList]::Synchronized((New-Object System.Collections.ArrayList))
$script:StateSync = [hashtable]::Synchronized($script:State)
$script:LoggedCount = 0
$script:Outputs = New-Object System.Collections.ArrayList

$timer = New-Object System.Windows.Forms.Timer
$timer.Interval = 400

function Write-Log {
    param([string]$Message)
    $stamp = (Get-Date).ToString('HH:mm:ss')
    $rtbLog.AppendText("[$stamp] $Message`r`n")
    $rtbLog.ScrollToCaret()
}

function Update-DriveList {
    $cbDrive.Items.Clear()
    $drives = Get-CimInstance Win32_LogicalDisk -Filter 'DriveType=2' -ErrorAction SilentlyContinue |
              Where-Object { $_.FreeSpace -gt 0 -and $_.Size -gt 0 }
    foreach ($d in $drives) {
        [void]$cbDrive.Items.Add(("{0}  {1} ({2} GB 可用)" -f $d.DeviceID, $d.VolumeName, [math]::Round($d.FreeSpace / 1GB, 1)))
    }
    if ($cbDrive.Items.Count -eq 0) { [void]$cbDrive.Items.Add('（未检测到 U 盘）') }
    $cbDrive.SelectedIndex = 0
}

function Add-PathToList {
    param([string]$Path)
    $added = 0
    if (Test-Path -LiteralPath $Path -PathType Container) {
        $files = Get-ChildItem -LiteralPath $Path -File -ErrorAction SilentlyContinue |
                 Where-Object { $VideoExt -contains $_.Extension.ToLower() }
        foreach ($f in $files) {
            if (-not $script:Jobs.Contains($f.FullName)) {
                [void]$script:Jobs.Add($f.FullName)
                [void]$lstFiles.Items.Add($f.FullName)
                $added++
            }
        }
    }
    elseif (Test-Path -LiteralPath $Path -PathType Leaf) {
        if ($VideoExt -contains ([System.IO.Path]::GetExtension($Path).ToLower())) {
            if (-not $script:Jobs.Contains($Path)) {
                [void]$script:Jobs.Add($Path)
                [void]$lstFiles.Items.Add($Path)
                $added++
            }
        }
    }
    $lblCount.Text = "共 $($script:Jobs.Count) 个文件"
    return $added
}

# ---------------- 事件 ----------------
$btnAddFiles.add_Click({
    $dlg = New-Object System.Windows.Forms.OpenFileDialog
    $dlg.Multiselect = $true
    $dlg.Filter = '视频文件|*.mp4;*.mkv;*.avi;*.mov;*.ts;*.m2ts;*.m4v;*.wmv;*.flv;*.rmvb;*.webm;*.mpg;*.mpeg|所有文件|*.*'
    if ($dlg.ShowDialog() -eq 'OK') {
        foreach ($f in $dlg.FileNames) { [void](Add-PathToList -Path $f) }
    }
})

$btnAddFolder.add_Click({
    $dlg = New-Object System.Windows.Forms.FolderBrowserDialog
    if ($dlg.ShowDialog() -eq 'OK') {
        $n = Add-PathToList -Path $dlg.SelectedPath
        Write-Log "已添加文件夹中的 $n 个视频：$($dlg.SelectedPath)"
    }
})

$btnClear.add_Click({
    $script:Jobs.Clear()
    $lstFiles.Items.Clear()
    $lblCount.Text = '共 0 个文件'
})

$dragEnter = {
    param($sender, $e)
    if ($e.Data.GetDataPresent([System.Windows.Forms.DataFormats]::FileDrop)) { $e.Effect = 'Copy' }
    else { $e.Effect = 'None' }
}
$dragDrop = {
    param($sender, $e)
    $paths = $e.Data.GetData([System.Windows.Forms.DataFormats]::FileDrop)
    $total = 0
    foreach ($p in $paths) { $total += (Add-PathToList -Path $p) }
    Write-Log "拖入 $($paths.Count) 项，新增 $total 个视频"
}
$form.add_DragEnter($dragEnter)
$lstFiles.add_DragEnter($dragEnter)
$form.add_DragDrop($dragDrop)
$lstFiles.add_DragDrop($dragDrop)

$btnOut.add_Click({
    $dlg = New-Object System.Windows.Forms.FolderBrowserDialog
    if ($dlg.ShowDialog() -eq 'OK') { $tbOut.Text = $dlg.SelectedPath }
})

$btnOpenOut.add_Click({
    $dir = $tbOut.Text.Trim()
    if (-not $dir -and $script:Outputs.Count -gt 0) { $dir = [System.IO.Path]::GetDirectoryName($script:Outputs[0]) }
    if ($dir -and (Test-Path -LiteralPath $dir)) { Start-Process explorer.exe -ArgumentList $dir }
})

$disabledControls = @($btnAddFiles, $btnAddFolder, $btnClear, $btnStart, $cbMode, $numMax, $tbOut, $btnOut, $chkHw, $chkSubs, $chkCopy, $cbDrive)

$btnStart.add_Click({
    if ($script:Jobs.Count -eq 0) { [System.Windows.Forms.MessageBox]::Show('请先添加视频文件。'); return }

    $modeKey = @('tv1080', 'tv720', 'shrink4k')[$cbMode.SelectedIndex]
    $maxMB = [int]$numMax.Value
    $outDir = $tbOut.Text.Trim()
    if ($outDir -and -not (Test-Path -LiteralPath $outDir)) {
        try { New-Item -ItemType Directory -Path $outDir | Out-Null } catch { [System.Windows.Forms.MessageBox]::Show('输出目录无法创建：' + $outDir); return }
    }

    $rtbLog.Clear()
    $script:Outputs.Clear()
    $script:StateSync['results'].Clear()
    $script:StateSync['index'] = 0
    $script:StateSync['pct'] = 0.0
    $script:StateSync['success'] = 0
    $script:StateSync['fail'] = 0
    $script:StateSync['stop'] = $false
    $script:StateSync['finished'] = $false
    $script:StateSync['process'] = $null
    $script:LoggedCount = 0

    $plans = New-Object System.Collections.ArrayList
    Write-Log "正在分析 $($script:Jobs.Count) 个文件…"
    foreach ($f in $script:Jobs) {
        try {
            $plan = New-TvJobPlan -Path $f -Mode $modeKey -MaxSizeMB $maxMB -Hardware:$chkHw.Checked -BurnSubtitles:$chkSubs.Checked
            if ($outDir) {
                $plan = Set-TvPlanOutput -Plan $plan -OutputPath (Join-Path $outDir ([System.IO.Path]::GetFileName($plan.Output)))
            }
            $hdrTag = if ($plan.IsHdr) { ' [HDR→SDR]' } else { '' }
            Write-Log ("{0}  {1}x{2} {3}fps{4}" -f $plan.Name, $plan.Info.Width, $plan.Info.Height, [math]::Round($plan.Info.Fps), $hdrTag)
            [void]$plans.Add($plan)
        }
        catch {
            $script:StateSync['fail']++
            [void]$script:StateSync['results'].Add("$f -> 分析失败: $($_.Exception.Message)")
            Write-Log "跳过：$([System.IO.Path]::GetFileName($f)) —— $($_.Exception.Message)"
        }
    }

    if ($plans.Count -eq 0) { Write-Log '没有可转换的文件。'; return }

    $script:StateSync['total'] = $plans.Count
    $script:StateSync['running'] = $true
    $script:StateSync['message'] = ''
    foreach ($c in $disabledControls) { $c.Enabled = $false }
    $btnStop.Enabled = $true
    $pb.Value = 0

    $corePath = (Join-Path $script:Root 'TVVideo.Core.ps1') -replace "'", "''"
    $workerScript = "param(`$jobs, `$state)`r`n. '$corePath'`r`nStart-TvBatch -Jobs `$jobs -State `$state"

    $runspace = [runspacefactory]::CreateRunspace()
    $runspace.ApartmentState = 'MTA'
    $runspace.ThreadOptions = 'ReuseThread'
    $runspace.Open()
    $ps = [powershell]::Create()
    $ps.Runspace = $runspace
    [void]$ps.AddScript($workerScript).AddArgument($plans).AddArgument($script:StateSync)
    $script:Runner = $ps
    $script:RunnerHandle = $ps.BeginInvoke()
    $script:RunnerRunspace = $runspace

    $timer.Start()
})

$btnStop.add_Click({
    $script:StateSync['stop'] = $true
    $proc = $script:StateSync['process']
    if ($proc) {
        try { if (-not $proc.HasExited) { $proc.Kill() } } catch { }
    }
    Write-Log '已请求停止，正在结束当前任务…'
})

$timer.add_Tick({
    $st = $script:StateSync
    $total = [int]$st['total']
    if ($total -gt 0) {
        $overall = (([int]$st['index'] + ([double]$st['pct'] / 100)) / $total) * 100
        $pb.Value = [int][math]::Min(100, [math]::Max(0, [math]::Round($overall)))
    }
    if ($st['currentName']) {
        $lblStatus.Text = ("{0}/{1}  {2}  {3}%" -f ([int]$st['index'] + 1), $total, $st['currentName'], [math]::Round([double]$st['pct']))
        if ($st['message']) { $lblStatus.Text += '  ' + $st['message'] }
    }

    $results = $st['results']
    while ($script:LoggedCount -lt $results.Count) {
        $item = $results[$script:LoggedCount]
        $parts = $item -split '\|', 3
        if ($parts[0] -eq 'OK') {
            $sizeMB = 0
            if (Test-Path -LiteralPath $parts[2]) { $sizeMB = [math]::Round((Get-Item -LiteralPath $parts[2]).Length / 1MB, 1) }
            [void]$script:Outputs.Add($parts[2])
            Write-Log ("完成：{0}  →  {1} MB" -f $parts[1], $sizeMB)
        }
        else {
            Write-Log ("失败：{0}  {1}" -f $parts[1], $parts[2])
        }
        $script:LoggedCount++
    }

    if ($st['finished']) {
        $timer.Stop()
        foreach ($c in $disabledControls) { $c.Enabled = $true }
        $btnStop.Enabled = $false
        $pb.Value = 100
        $lblStatus.Text = ("全部完成：成功 {0}，失败 {1}" -f $st['success'], $st['fail'])

        if ($script:Outputs.Count -gt 0) {
            foreach ($o in $script:Outputs) {
                try {
                    $r = Get-TvMediaInfo -Path $o
                    Write-Log ("校验：{0}  {1}x{2}  {3}  {4}ch  {5} MB" -f [System.IO.Path]::GetFileName($o), $r.Width, $r.Height, $r.VideoCodec, $r.AudioChannels, [math]::Round($r.SizeBytes / 1MB, 1))
                } catch { }
            }
        }

        if ($chkCopy.Checked -and $script:Outputs.Count -gt 0) {
            $driveId = (($cbDrive.SelectedItem -as [string]) -split ' ')[0]
            if ($driveId -notmatch '^[A-Za-z]:$') {
                Write-Log '未检测到可用的 U 盘，跳过复制。'
            }
            else {
                $need = 0
                foreach ($o in $script:Outputs) { $need += (Get-Item -LiteralPath $o).Length }
                $disk = Get-CimInstance Win32_LogicalDisk -Filter "DeviceID='$driveId'" -ErrorAction SilentlyContinue
                if (-not $disk) {
                    Write-Log "找不到 U 盘 $driveId"
                }
                elseif ($disk.FreeSpace -lt $need) {
                    Write-Log ("U 盘空间不足：需要 {0} MB，可用 {1} MB" -f [math]::Round($need / 1MB), [math]::Round($disk.FreeSpace / 1MB))
                }
                else {
                    foreach ($o in $script:Outputs) {
                        try {
                            $target = Join-Path "$driveId\" ([System.IO.Path]::GetFileName($o))
                            Copy-Item -LiteralPath $o -Destination $target -Force
                            Write-Log "已复制到 U 盘：$target"
                        } catch { Write-Log "复制失败：$($_.Exception.Message)" }
                    }
                }
            }
        }
    }
})

$form.add_FormClosing({
    $script:StateSync['stop'] = $true
    $proc = $script:StateSync['process']
    if ($proc) { try { if (-not $proc.HasExited) { $proc.Kill() } } catch { } }
})

Update-DriveList

if ($SelfTest) {
    Write-Output 'form_ok'
    $form.Dispose()
    exit 0
}

[void]$form.ShowDialog()
