param(
    [string]$Api = "http://127.0.0.1:9420"
)

$ErrorActionPreference = "Continue"

$Utf8NoBom = New-Object System.Text.UTF8Encoding $false
[Console]::OutputEncoding = $Utf8NoBom
$OutputEncoding = $Utf8NoBom

$Esc = [char]27
$Purple = "$Esc[38;2;225;53;255m"
$Cyan = "$Esc[38;2;128;255;234m"
$Yellow = "$Esc[38;2;241;250;140m"
$Green = "$Esc[38;2;80;250;123m"
$Red = "$Esc[38;2;255;99;99m"
$Reset = "$Esc[0m"

function Write-Section {
    param([string]$Title)
    Write-Host ""
    Write-Host "$Purple-- $Title $Reset"
}

function Write-Check {
    param(
        [string]$Name,
        [bool]$Ok,
        [string]$Detail = ""
    )
    $color = if ($Ok) { $Green } else { $Yellow }
    $marker = if ($Ok) { "ok" } else { "warn" }
    Write-Host ("  {0}{1,-4}{2} {3}{4}{2}" -f $color, $marker, $Reset, $Cyan, $Name) -NoNewline
    if ($Detail) {
        Write-Host " $Detail"
    } else {
        Write-Host ""
    }
}

function Get-ApiItems {
    param([object]$Envelope)

    if ($null -eq $Envelope -or $null -eq $Envelope.data) {
        return @()
    }

    $itemsProperty = $Envelope.data.PSObject.Properties["items"]
    if ($itemsProperty) {
        return @($itemsProperty.Value)
    }

    return @($Envelope.data)
}

function Test-IsAdministrator {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = [Security.Principal.WindowsPrincipal]::new($identity)
    $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

Write-Host "$Purple Hypercolor Windows Diagnostics $Reset"

Write-Section "Privileges"
Write-Check "Elevated shell" (Test-IsAdministrator) "current shell admin token"

Write-Section "Services"
foreach ($name in @("HypercolorSmBus", "Hypercolor", "PawnIO", "pawnio", "SignalRgb.Service")) {
    $svc = Get-Service -Name $name -ErrorAction SilentlyContinue
    if ($svc) {
        Write-Check $name ($svc.Status -eq "Running") "$($svc.Status), $($svc.StartType)"
        if ($name -eq "Hypercolor" -or $name -eq "HypercolorSmBus") {
            $svcReg = "HKLM:\SYSTEM\CurrentControlSet\Services\$name"
            $envValue = (Get-ItemProperty -Path $svcReg -Name Environment -ErrorAction SilentlyContinue).Environment
            foreach ($entry in @($envValue)) {
                Write-Host "       env $entry"
            }
        }
    } else {
        Write-Check $name $false "not installed"
    }
}

Write-Section "SMBus Broker"
$broker = Get-CimInstance Win32_Service -Filter "Name='HypercolorSmBus'" -ErrorAction SilentlyContinue
if ($broker) {
    Write-Check "Registration" $true "$($broker.StartMode), runs as $($broker.StartName)"
    Write-Host "       binary $($broker.PathName)"
    # ExitCode 1077 means not started since boot, 0 a clean stop, 1066 the
    # broker's own code in ServiceSpecificExitCode (1 request loop failed,
    # 2 runtime failed), 1067 a crash.
    Write-Check "State" ($broker.State -eq "Running") "$($broker.State), exit code $($broker.ExitCode), service-specific exit code $($broker.ServiceSpecificExitCode)"

} else {
    Write-Check "Registration" $false "HypercolorSmBus is not registered"
}

# The broker and the hardware support setup log to the machine log
# directory, outside the installed release. The setup log is there even
# when the broker never registered.
$machineLogDir = Join-Path $env:ProgramData "Hypercolor\logs"
foreach ($log in @("smbus-broker.log", "hardware-support.log")) {
    $logPath = Join-Path $machineLogDir $log
    if (Test-Path -LiteralPath $logPath) {
        Write-Check $log $true $logPath
        Get-Content -LiteralPath $logPath -Tail 30 | ForEach-Object { Write-Host "       $_" }
    } else {
        Write-Check $log $false "not found at $logPath"
    }
}

try {
    $events = @(Get-WinEvent -FilterHashtable @{
            LogName      = "System"
            ProviderName = "Service Control Manager"
            StartTime    = (Get-Date).AddDays(-14)
        } -ErrorAction Stop |
        Where-Object { $_.Message -match "Hypercolor SMBus Broker|HypercolorSmBus|hypercolor-smbus-service" } |
        Select-Object -First 20)
    Write-Check "Service Control Manager events" $true "$($events.Count) in the last 14 days"
    foreach ($scmEvent in $events) {
        $line = ($scmEvent.Message -split "`r?`n")[0]
        Write-Host "       $($scmEvent.TimeCreated.ToString('s')) $($scmEvent.Id) $line"
    }
} catch {
    Write-Check "Service Control Manager events" $false $_.Exception.Message
}

Write-Section "PawnIO Files"
$pawnIoDll = "C:\Program Files\PawnIO\PawnIOLib.dll"
Write-Check "PawnIOLib.dll" (Test-Path -LiteralPath $pawnIoDll) $pawnIoDll

$moduleDirs = @(Join-Path (Split-Path -Parent $pawnIoDll) "modules")
if ($broker -and $broker.PathName -match '^"([^"]+)"|^(.+?\.exe)(?:\s|$)') {
    $binary = if ($Matches[1]) { $Matches[1] } else { $Matches[2] }
    $moduleDirs += Join-Path (Split-Path -Parent $binary) "pawnio\modules"
}
foreach ($module in @(
    "SmbusI801.bin",
    "SmbusPIIX4.bin",
    "SmbusNCT6793.bin",
    "IntelMSR.bin",
    "AMDFamily17.bin"
)) {
    $paths = @($moduleDirs | ForEach-Object { Join-Path $_ $module })
    $found = $paths | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } | Select-Object -First 1
    if ($found) {
        Write-Check $module $true $found
    } else {
        Write-Check $module $false ($paths -join ", ")
    }
}

Write-Section "Hypercolor Processes"
$processes = @()
$processes += @(Get-CimInstance Win32_Process -Filter "name='hypercolor-daemon.exe'" -ErrorAction SilentlyContinue)
$processes += @(Get-CimInstance Win32_Process -Filter "name='hypercolor-smbus-service.exe'" -ErrorAction SilentlyContinue)
if ($processes) {
    foreach ($process in $processes) {
        $owner = "unknown"
        try {
            $ownerInfo = Invoke-CimMethod -InputObject $process -MethodName GetOwner
            if ($ownerInfo.ReturnValue -eq 0) {
                $owner = "$($ownerInfo.Domain)\$($ownerInfo.User)"
            }
        } catch {}
        Write-Check $process.Name $true "pid=$($process.ProcessId) owner=$owner"
        Write-Host "       $($process.CommandLine)"
    }
} else {
    Write-Check "hypercolor-daemon.exe / hypercolor-smbus-service.exe" $false "not running"
}

Write-Section "API"
$diagnose = $null
try {
    $system = Invoke-RestMethod -Uri "$Api/api/v1/system" -TimeoutSec 2
    $status = $system.data.status
    Write-Check "Daemon status" $true "$Api/api/v1/system"
    if ($system.data.identity.version) {
        Write-Host "       version=$($system.data.identity.version)"
    }
} catch {
    Write-Check "Daemon status" $false $_.Exception.Message
}

try {
    $devices = Invoke-RestMethod -Uri "$Api/api/v1/devices" -TimeoutSec 2
    $items = Get-ApiItems $devices
    $count = @($items).Count
    Write-Check "Devices endpoint" $true "$count device(s)"
    foreach ($device in @($items)) {
        $backend = if ($device.origin.backend_id) { $device.origin.backend_id } else { "unknown" }
        Write-Host "       $($device.name) [$backend] $($device.id)"
    }
} catch {
    Write-Check "Devices endpoint" $false $_.Exception.Message
}

Write-Section "Daemon Diagnostics"
try {
    $body = @{ system = $true } | ConvertTo-Json -Compress
    $diagnose = Invoke-RestMethod -Method Post -Uri "$Api/api/v1/diagnose" -Body $body -ContentType "application/json" -TimeoutSec 10
    foreach ($check in @($diagnose.data.checks)) {
        $ok = $check.status -eq "pass"
        Write-Check "$($check.category).$($check.name)" $ok "$($check.status): $($check.detail)"
    }

    $latest = $diagnose.data.snapshot.render.latest_frame
    if ($latest) {
        Write-Host "       frame=$($latest.frame_token) source=$($latest.output_frame_source) stale=$($latest.gpu_sample_stale) sample_us=$($latest.sample_us) push_us=$($latest.push_us) devices=$($latest.devices_written) leds=$($latest.total_leds)"
    }

    $window = $diagnose.data.snapshot.render.recent_window
    if ($window) {
        Write-Host "       recent frames=$($window.frames) current=$($window.output_current_frame) published=$($window.output_published_frame) routed_reuse=$($window.output_routed_reuse) stale=$($window.gpu_sample_stale)"
    }

    $usb = $diagnose.data.snapshot.usb
    if ($usb) {
        Write-Host "       usb display lane frames=$($usb.display_frames_total) delayed_for_led=$($usb.display_frames_delayed_for_led_total) wait_max_ms=$($usb.display_led_priority_wait_max_ms)"
    }
} catch {
    Write-Check "Daemon diagnostics" $false $_.Exception.Message
}

Write-Section "Device Output Queues"
if ($diagnose -and $diagnose.data.snapshot.device_output) {
    $output = $diagnose.data.snapshot.device_output
    Write-Check "Queue snapshot" ($output.lagging_queues -eq 0 -and $output.errors_total -eq 0) "queues=$($output.queues) usb=$($output.usb_queues) lagging=$($output.lagging_queues) dropped_total=$($output.dropped_frames_total) errors_total=$($output.errors_total)"
    foreach ($queue in @($output.items)) {
        $ok = -not $queue.worker_finished -and $queue.errors_total -eq 0
        $fps = "{0:n1}/{1:n1}" -f [double]$queue.fps_sent, [double]$queue.fps_queued
        Write-Check "$($queue.backend_id):$($queue.id)" $ok "fps sent/queued=$fps target=$($queue.fps_target) dropped=$($queue.frames_dropped) queue_wait_ms=$($queue.avg_queue_wait_ms) write_ms=$($queue.avg_write_ms) last_sent_ms=$($queue.last_sent_ago_ms)"
        if ($queue.last_error) {
            Write-Host "       last_error=$($queue.last_error)"
        }
    }
} else {
    Write-Check "Queue snapshot" $false "diagnose snapshot unavailable"
}

Write-Section "Competing Software"
try {
    $conflicts = Invoke-RestMethod -Uri "$Api/api/v1/system/conflicts" -TimeoutSec 3
    $status = $conflicts.data
    $running = @($status.conflicts)
    if (-not $status.scanned) {
        Write-Check "Competing software" $false "the daemon has not scanned yet"
    } elseif (-not $status.supported) {
        Write-Check "Competing software" $true "not inspected on this platform"
    } elseif ($status.scan_failed -and $running.Count -eq 0) {
        Write-Check "Competing software" $false "the latest scan failed, so competing programs are unknown"
    } elseif ($status.scan_failed) {
        Write-Check "Competing software" $false "the latest scan failed; showing the last successful one"
    }
    if ($status.scanned -and $status.supported -and -not $status.scan_failed -and $running.Count -eq 0) {
        Write-Check "Competing software" $true "none running"
    } elseif ($running.Count -gt 0) {
        foreach ($conflict in $running) {
            Write-Check $conflict.name $false ("matched " + (@($conflict.matched) -join ", "))
            Write-Host "       $($conflict.remedy)"
        }
    }
} catch {
    Write-Check "Competing software" $false $_.Exception.Message
}

Write-Section "Unclaimed USB Devices"
try {
    $unclaimed = Invoke-RestMethod -Uri "$Api/api/v1/devices/unclaimed" -TimeoutSec 3
    $items = @(Get-ApiItems $unclaimed)
    Write-Check "Unclaimed endpoint" $true "$($items.Count) device(s) no enabled driver claims"
    foreach ($device in $items) {
        $id = "{0:X4}:{1:X4}" -f [int]$device.vendor_id, [int]$device.product_id
        $classes = (@($device.interface_classes) | ForEach-Object { "0x{0:X2}" -f [int]$_ }) -join ","
        Write-Host "       $id $($device.manufacturer) $($device.product) interface_classes=[$classes] claimable_by=$($device.claimable_by)"
    }
} catch {
    Write-Check "Unclaimed endpoint" $false $_.Exception.Message
}

Write-Section "USB Driver Bindings"
# Which Windows driver owns each USB device and interface: HidUsb, WinUSB,
# usbccgp, a vendor filter. Instance serials are left out.
try {
    $usbNodes = @(Get-CimInstance Win32_PnPEntity -ErrorAction Stop |
        Where-Object { $_.PNPDeviceID -like "USB\VID_*" } |
        Sort-Object PNPDeviceID)
    Write-Check "USB device nodes" $true "$($usbNodes.Count) present"
    foreach ($node in $usbNodes) {
        $hardwareId = ($node.PNPDeviceID -split "\\")[1]
        $service = if ($node.Service) { $node.Service } else { "(none)" }
        Write-Host ("       {0,-32} {1,-12} {2} [{3}]" -f $hardwareId, $service, $node.Name, $node.Status)
    }
} catch {
    Write-Check "USB device nodes" $false $_.Exception.Message
}

Write-Host ""
Write-Host "$Yellow Tip:$Reset Hypercolor should usually run as your user. Only the SMBus broker should be a service:"
Write-Host "      Start-Service HypercolorSmBus"
