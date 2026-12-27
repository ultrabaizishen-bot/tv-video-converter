# TVVideo.Core.ps1 —— 电视播放转码核心逻辑
# 供 TVVideo.ps1（图形界面）引用；也可单独引入做批量调用。

$script:TvModes = [ordered]@{
    tv1080   = @{ Label = '夏普电视 1080p（推荐）'; Height = 1080; Tag = '1080p' }
    tv720    = @{ Label = '省空间 720p';            Height = 720;  Tag = '720p'  }
    shrink4k = @{ Label = '仅压缩体积（保留 4K）';  Height = 0;    Tag = '4k'    }
}

function Resolve-TvTool {
    param([Parameter(Mandatory)][string]$Name)

    $local = @((Join-Path $PSScriptRoot "$Name.exe"), (Join-Path $PSScriptRoot "bin\$Name.exe"))
    foreach ($p in $local) {
        if (Test-Path -LiteralPath $p) { return $p }
    }

    $cmd = Get-Command "$Name.exe" -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }

    $pkgRoot = Join-Path $env:LOCALAPPDATA 'Microsoft\WinGet\Packages'
    if (Test-Path -LiteralPath $pkgRoot) {
        $hit = Get-ChildItem -LiteralPath $pkgRoot -Filter "$Name.exe" -Recurse -ErrorAction SilentlyContinue |
               Select-Object -First 1
        if ($hit) { return $hit.FullName }
    }

    foreach ($dir in @('C:\ffmpeg', "$env:ProgramFiles\ffmpeg", "${env:ProgramFiles(x86)}\ffmpeg")) {
        $candidate = Join-Path $dir "$Name.exe"
        if (Test-Path -LiteralPath $candidate) { return $candidate }
    }

    throw "找不到 $Name.exe。请安装 ffmpeg，或把 ffmpeg.exe / ffprobe.exe 放到本工具目录。"
}

function Get-TvMediaInfo {
    param([Parameter(Mandatory)][string]$Path)

    $ffprobe = Resolve-TvTool -Name 'ffprobe'
    $json = & $ffprobe -v error -print_format json -show_streams -show_format -- "$Path" 2>$null | Out-String
    if (-not $json.Trim()) { throw "无法读取媒体信息：$Path" }

    $obj = $json | ConvertFrom-Json
    $v = @($obj.streams | Where-Object { $_.codec_type -eq 'video' })[0]
    if (-not $v) { throw "文件里没有视频流：$Path" }
    $a = @($obj.streams | Where-Object { $_.codec_type -eq 'audio' })[0]
    $subs = @($obj.streams | Where-Object { $_.codec_type -eq 'subtitle' })
    $textSub = @($subs | Where-Object { $_.codec_name -in @('subrip', 'ass', 'ssa', 'mov_text', 'webvtt', 'text') })

    $fps = 0.0
    if ("$($v.avg_frame_rate)" -match '^(\d+)/(\d+)$') {
        $num = [double]$Matches[1]; $den = [double]$Matches[2]
        if ($den -gt 0) { $fps = [math]::Round($num / $den, 3) }
    }

    [pscustomobject]@{
        Path           = $Path
        Duration       = [double]$obj.format.duration
        SizeBytes      = [double]$obj.format.size
        Width          = [int]$v.width
        Height         = [int]$v.height
        Fps            = $fps
        VideoCodec     = "$($v.codec_name)"
        PixFmt         = "$($v.pix_fmt)"
        ColorTransfer  = "$($v.color_transfer)"
        ColorPrimaries = "$($v.color_primaries)"
        IsHdr          = ([bool](($v.color_transfer -in @('smpte2084', 'arib-std-b67')) -or ($v.color_primaries -eq 'bt2020')))
        AudioCodec     = if ($a) { "$($a.codec_name)" } else { $null }
        AudioChannels  = if ($a) { [int]$a.channels } else { 0 }
        SubtitleCount  = $subs.Count
        TextSubIndex   = if ($textSub.Count -gt 0) { [int]$textSub[0].index } else { -1 }
    }
}

function Get-TvHardwareEncoder {
    $gpus = (Get-CimInstance Win32_VideoController -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Name) -join ' '
    if ($gpus -match 'NVIDIA') { return 'h264_nvenc' }
    if ($gpus -match 'Intel')  { return 'h264_qsv' }
    if ($gpus -match 'AMD|Radeon') { return 'h264_amf' }
    return 'libx264'
}

function ConvertTo-TvSafeBaseName {
    param([Parameter(Mandatory)][string]$Path)

    $base = [System.IO.Path]::GetFileNameWithoutExtension($Path)
    $base = $base -replace '[\\/:*?"<>|]', '_'
    $base = $base.Trim()
    if ($base.Length -gt 40) { $base = $base.Substring(0, 40) }
    if (-not $base) { $base = 'video' }
    return $base
}

function ConvertTo-TvArgString {
    param([string[]]$ArgumentList)

    $quoted = foreach ($a in $ArgumentList) {
        if ($a -match '[\s"]' -or $a -eq '') { '"' + ($a -replace '"', '\"') + '"' } else { $a }
    }
    return ($quoted -join ' ')
}

function New-TvArgList {
    param(
        [Parameter(Mandatory)][string]$Path,
        [Parameter(Mandatory)][string]$OutputPath,
        [string[]]$Filters,
        [string[]]$CodecArgs
    )

    return @(
        '-hide_banner', '-nostdin', '-y', '-loglevel', 'error',
        '-i', $Path,
        '-map', '0:v:0', '-map', '0:a:0?',
        '-vf', ($Filters -join ',')
    ) + $CodecArgs + @(
        '-c:a', 'aac', '-b:a', '160k', '-ac', '2', '-ar', '48000',
        '-movflags', '+faststart',
        '-progress', 'pipe:1', '-nostats',
        $OutputPath
    )
}

function New-TvJobPlan {
    param(
        [Parameter(Mandatory)][string]$Path,
        [string]$OutputPath,
        [ValidateSet('tv1080', 'tv720', 'shrink4k')][string]$Mode = 'tv1080',
        [int]$MaxSizeMB = 0,
        [switch]$Hardware,
        [switch]$BurnSubtitles,
        [int]$Crf = 0
    )

    $info = Get-TvMediaInfo -Path $Path
    $modeCfg = $script:TvModes[$Mode]
    $isShrink = ($Mode -eq 'shrink4k')
    $targetH = [int]$modeCfg.Height

    if (-not $OutputPath) {
        $dir = [System.IO.Path]::GetDirectoryName($Path)
        $OutputPath = Join-Path $dir ("{0}_{1}.mp4" -f (ConvertTo-TvSafeBaseName -Path $Path), $modeCfg.Tag)
    }

    $filters = @()
    if (-not $isShrink) {
        if ($info.Height -gt $targetH) {
            $filters += "scale=-2:${targetH}:flags=lanczos"
        } elseif ($info.Width -gt 1920 -and $targetH -eq 1080) {
            $filters += 'scale=1920:-2:flags=lanczos'
        }
    }
    if ($BurnSubtitles -and $info.TextSubIndex -ge 0) {
        $subPath = ($Path -replace '\\', '/') -replace ':', '\:'
        $subPath = $subPath -replace "'", "\'"
        $filters += "subtitles=filename='$subPath':si=$($info.TextSubIndex):force_style='FontName=Microsoft YaHei,FontSize=22,Outline=1,Shadow=1'"
    }
    $filters += 'format=yuv420p'

    $videoKbps = 0
    if ($MaxSizeMB -gt 0 -and $info.Duration -gt 0) {
        $videoKbps = [int][math]::Floor(($MaxSizeMB * 8 * 1024 / $info.Duration) - 160)
        if ($videoKbps -lt 250) { $videoKbps = 250 }
    }

    $codecArgs = @()
    if ($isShrink) {
        $useCrf = if ($Crf -gt 0) { $Crf } else { 24 }
        $codecArgs = @('-c:v', 'libx265', '-preset', 'fast', '-crf', "$useCrf", '-tag:v', 'hvc1', '-pix_fmt', 'yuv420p')
    }
    else {
        $level = if ($targetH -ge 1080 -and ($info.Fps -gt 31 -or $videoKbps -gt 14000)) { '4.2' } else { '4.0' }
        $encoder = if ($Hardware) { Get-TvHardwareEncoder } else { 'libx264' }
        switch ($encoder) {
            'h264_nvenc' {
                if ($videoKbps -gt 0) {
                    $codecArgs = @('-c:v', 'h264_nvenc', '-preset', 'p5', '-rc', 'vbr', '-b:v', "${videoKbps}k", '-maxrate', "${videoKbps}k", '-bufsize', "$($videoKbps * 2)k")
                } else {
                    $cq = if ($Crf -gt 0) { $Crf + 2 } else { 23 }
                    $codecArgs = @('-c:v', 'h264_nvenc', '-preset', 'p5', '-rc', 'vbr', '-cq', "$cq", '-b:v', '0')
                }
                $codecArgs += @('-profile:v', 'high', '-level', $level)
            }
            'h264_qsv' {
                if ($videoKbps -gt 0) {
                    $codecArgs = @('-c:v', 'h264_qsv', '-b:v', "${videoKbps}k", '-maxrate', "${videoKbps}k", '-bufsize', "$($videoKbps * 2)k")
                } else {
                    $gq = if ($Crf -gt 0) { $Crf } else { 22 }
                    $codecArgs = @('-c:v', 'h264_qsv', '-global_quality', "$gq")
                }
                $codecArgs += @('-profile:v', 'high', '-level', $level)
            }
            'h264_amf' {
                if ($videoKbps -gt 0) {
                    $codecArgs = @('-c:v', 'h264_amf', '-quality', 'balanced', '-rc', 'cbr', '-b:v', "${videoKbps}k", '-maxrate', "${videoKbps}k", '-bufsize', "$($videoKbps * 2)k")
                } else {
                    $codecArgs = @('-c:v', 'h264_amf', '-quality', 'balanced', '-rc', 'cqp', '-qp_i', '22', '-qp_p', '24', '-qp_b', '26')
                }
                $codecArgs += @('-profile:v', 'high', '-level', $level)
            }
            default {
                if ($videoKbps -gt 0) {
                    $codecArgs = @('-c:v', 'libx264', '-preset', 'medium', '-b:v', "${videoKbps}k", '-maxrate', "$([int]($videoKbps * 1.2))k", '-bufsize', "$($videoKbps * 2)k")
                } else {
                    $useCrf = if ($Crf -gt 0) { $Crf } elseif ($Mode -eq 'tv720') { 23 } else { 21 }
                    $codecArgs = @('-c:v', 'libx264', '-preset', 'medium', '-crf', "$useCrf")
                }
                $codecArgs += @('-profile:v', 'high', '-level', $level, '-pix_fmt', 'yuv420p')
            }
        }
    }

    $argList = New-TvArgList -Path $Path -OutputPath $OutputPath -Filters $filters -CodecArgs $codecArgs

    $fallbackArgString = $null
    $fallbackArgList = $null
    if ($info.IsHdr -and -not $isShrink) {
        $tonemap = 'libplacebo=tonemapping=bt.2390:colorspace=bt709:color_primaries=bt709:color_trc=bt709:range=tv'
        $hdrFilters = @($tonemap) + $filters
        $argList = New-TvArgList -Path $Path -OutputPath $OutputPath -Filters $hdrFilters -CodecArgs $codecArgs
        $fallbackArgList = New-TvArgList -Path $Path -OutputPath $OutputPath -Filters $filters -CodecArgs $codecArgs
        $fallbackArgString = ConvertTo-TvArgString -ArgumentList $fallbackArgList
    }

    return [pscustomobject]@{
        Input               = $Path
        Output              = $OutputPath
        Name                = [System.IO.Path]::GetFileName($Path)
        Duration            = $info.Duration
        Info                = $info
        FfmpegArgs          = $argList
        ArgString           = (ConvertTo-TvArgString -ArgumentList $argList)
        FallbackFfmpegArgs  = $fallbackArgList
        FallbackArgString   = $fallbackArgString
        Ffmpeg              = (Resolve-TvTool -Name 'ffmpeg')
        IsHdr               = $info.IsHdr
        TargetH             = $targetH
    }
}

function Set-TvPlanOutput {
    param(
        [Parameter(Mandatory)]$Plan,
        [Parameter(Mandatory)][string]$OutputPath
    )

    $Plan.Output = $OutputPath
    $main = @($Plan.FfmpegArgs[0..($Plan.FfmpegArgs.Count - 2)]) + @($OutputPath)
    $Plan.FfmpegArgs = $main
    $Plan.ArgString = ConvertTo-TvArgString -ArgumentList $main
    if ($Plan.FallbackFfmpegArgs) {
        $fb = @($Plan.FallbackFfmpegArgs[0..($Plan.FallbackFfmpegArgs.Count - 2)]) + @($OutputPath)
        $Plan.FallbackFfmpegArgs = $fb
        $Plan.FallbackArgString = ConvertTo-TvArgString -ArgumentList $fb
    }
    return $Plan
}

function Start-TvBatch {
    param(
        [Parameter(Mandatory)]$Jobs,
        [Parameter(Mandatory)]$State
    )

    for ($i = 0; $i -lt $Jobs.Count; $i++) {
        if ($State['stop']) { break }
        $job = $Jobs[$i]
        $State['index'] = $i
        $State['currentName'] = $job.Name
        $State['pct'] = 0.0
        $State['message'] = ''
        $ok = $false
        $err = ''
        $lastLine = ''
        $candidates = @($job.ArgString)
        if ($job.FallbackArgString) { $candidates += $job.FallbackArgString }

        foreach ($argStr in $candidates) {
            if ($State['stop']) { break }
            $psi = New-Object System.Diagnostics.ProcessStartInfo
            $psi.FileName = $job.Ffmpeg
            $psi.Arguments = $argStr
            $psi.UseShellExecute = $false
            $psi.RedirectStandardOutput = $true
            $psi.RedirectStandardError = $true
            $psi.CreateNoWindow = $true
            $p = New-Object System.Diagnostics.Process
            $p.StartInfo = $psi
            $State['process'] = $p
            try { [void]$p.Start() } catch { $err = $_.Exception.Message; break }
            $last = 0.0
            while (-not $p.StandardOutput.EndOfStream) {
                $line = $p.StandardOutput.ReadLine()
                if ($line -like 'out_time=*' -and $job.Duration -gt 0) {
                    $stamp = $line.Substring(9)
                    if ($stamp -match '^(\d+):(\d+):(\d+(?:\.\d+)?)$') {
                        $sec = ([int]$Matches[1]) * 3600 + ([int]$Matches[2]) * 60 + [double]$Matches[3]
                        $pct = [math]::Min(99.0, [math]::Round($sec / $job.Duration * 100, 1))
                        if ($pct -gt $last) { $last = $pct; $State['pct'] = $pct }
                    }
                }
            }
            $err = $p.StandardError.ReadToEnd()
            $p.WaitForExit()
            $code = $p.ExitCode
            $State['process'] = $null
            $p.Dispose()
            if ($code -eq 0) { $ok = $true; break }
            if ($argStr -eq $job.ArgString -and $job.FallbackArgString) {
                $State['message'] = '色调映射失败，改用兼容模式重试…'
            }
        }

        if ($State['stop']) { break }
        if ($ok) {
            $State['success'] = [int]$State['success'] + 1
            [void]$State['results'].Add("OK|$($job.Name)|$($job.Output)")
        }
        else {
            $State['fail'] = [int]$State['fail'] + 1
            if ($err) { $lastLine = ($err.Trim() -split "`n" | Select-Object -Last 1) }
            [void]$State['results'].Add("FAIL|$($job.Name)|$lastLine")
        }
    }
    $State['finished'] = $true
    $State['running'] = $false
}

function Invoke-TvConvert {
    param(
        [Parameter(Mandatory)][string]$Path,
        [string]$OutputPath,
        [ValidateSet('tv1080', 'tv720', 'shrink4k')][string]$Mode = 'tv1080',
        [int]$MaxSizeMB = 0,
        [switch]$Hardware,
        [switch]$BurnSubtitles,
        [int]$Crf = 0,
        [scriptblock]$OnProgress,
        [switch]$DryRun
    )

    $plan = New-TvJobPlan -Path $Path -OutputPath $OutputPath -Mode $Mode `
        -MaxSizeMB $MaxSizeMB -Hardware:$Hardware -BurnSubtitles:$BurnSubtitles -Crf $Crf

    if ($DryRun) { return $plan }

    $result = Invoke-TvFfmpegProcess -Ffmpeg $plan.Ffmpeg -ArgString $plan.ArgString -Duration $plan.Duration -OnProgress $OnProgress
    if ($result.ExitCode -ne 0 -and $plan.FallbackArgString) {
        if ($OnProgress) { & $OnProgress 0 }
        $result = Invoke-TvFfmpegProcess -Ffmpeg $plan.Ffmpeg -ArgString $plan.FallbackArgString -Duration $plan.Duration -OnProgress $OnProgress
        $result.UsedFallback = $true
    }

    if ($result.ExitCode -ne 0) { throw "ffmpeg 失败（退出码 $($result.ExitCode)）：`n$($result.Error.Trim())" }
    if ($OnProgress) { & $OnProgress 100 }

    return [pscustomobject]@{ Plan = $plan; ExitCode = $result.ExitCode; UsedFallback = [bool]$result.UsedFallback }
}

function Invoke-TvFfmpegProcess {
    param(
        [Parameter(Mandatory)][string]$Ffmpeg,
        [Parameter(Mandatory)][string]$ArgString,
        [double]$Duration = 0,
        [scriptblock]$OnProgress
    )

    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $Ffmpeg
    $psi.Arguments = $ArgString
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.CreateNoWindow = $true

    $p = New-Object System.Diagnostics.Process
    $p.StartInfo = $psi
    if (-not $p.Start()) { throw '无法启动 ffmpeg' }

    while (-not $p.StandardOutput.EndOfStream) {
        $line = $p.StandardOutput.ReadLine()
        if ($line -like 'out_time=*') {
            $stamp = $line.Substring(9)
            if ($stamp -match '^(\d+):(\d+):(\d+(?:\.\d+)?)$' -and $Duration -gt 0) {
                $sec = ([int]$Matches[1]) * 3600 + ([int]$Matches[2]) * 60 + [double]$Matches[3]
                $pct = [math]::Min(99.0, [math]::Round($sec / $Duration * 100, 1))
                if ($OnProgress) { & $OnProgress $pct }
            }
        }
    }
    $errText = $p.StandardError.ReadToEnd()
    $p.WaitForExit()
    $code = $p.ExitCode
    $p.Dispose()

    return [pscustomobject]@{ ExitCode = $code; Error = $errText; UsedFallback = $false }
}
