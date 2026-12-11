<#
.SYNOPSIS
    KORTA-MUQA Swiss-Watch End-to-End & Stress Verification Harness (Windows PowerShell 5.1).
.DESCRIPTION
    Launches muqa-server.exe on an isolated port (default MUQA_PORT=17777) with a temporary
    SQLite database (MUQA_DB_PATH), exercises the full cognitive lifecycle (Zero-Knowledge Genesis,
    HTML UI check, Phase 1 read-only PC scan, Curiosity Queue, Phase 2 live open-web exploration,
    Dream consolidation, Russian Q&A + adversarial/malformed payload stress, Truth Mode claim
    verification, Reset-to-Zero, GPU 0 MiB VRAM & RAM footprint verification, and clean shutdown),
    and cleans up temporary artifacts.
#>
[CmdletBinding()]
param(
    [int]$Port = 17777,
    [string]$BinaryPath = "",
    [string]$DbPath = "",
    [int]$WebExploreSeconds = 14,
    [switch]$KeepDb
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

try {
    [Console]::OutputEncoding = [System.Text.Encoding]::UTF8
} catch {
    # Non-interactive hosts may not allow setting Console.OutputEncoding
}

# ==============================================================================
# Paths & Configuration
# ==============================================================================
$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$RepoRoot = Split-Path -Parent $ScriptDir

if ([string]::IsNullOrWhiteSpace($BinaryPath)) {
    $releaseBin = Join-Path $RepoRoot "target\release\muqa-server.exe"
    $debugBin = Join-Path $RepoRoot "target\debug\muqa-server.exe"
    $candidates = @()
    if (Test-Path -LiteralPath $releaseBin) { $candidates += Get-Item -LiteralPath $releaseBin }
    if (Test-Path -LiteralPath $debugBin) { $candidates += Get-Item -LiteralPath $debugBin }
    if ($candidates.Count -eq 0) {
        Write-Host "[FATAL] muqa-server.exe not found in target\release or target\debug. Build first with: cargo build -j 4" -ForegroundColor Red
        exit 2
    }
    $BinaryPath = ($candidates | Sort-Object LastWriteTimeUtc -Descending | Select-Object -First 1).FullName
}

if (-not (Test-Path -LiteralPath $BinaryPath)) {
    Write-Host "[FATAL] Specified BinaryPath does not exist: $BinaryPath" -ForegroundColor Red
    exit 2
}

if ([string]::IsNullOrWhiteSpace($DbPath)) {
    $DbPath = Join-Path $env:TEMP ("muqa_e2e_test_" + $Port + ".db")
}

$StdoutLog = Join-Path $env:TEMP ("muqa_e2e_stdout_" + $Port + ".log")
$StderrLog = Join-Path $env:TEMP ("muqa_e2e_stderr_" + $Port + ".log")
$BaseUrl = "http://127.0.0.1:$Port"

# ==============================================================================
# Pure-ASCII UTF-8 Decoders for Russian Test Strings (immune to PS 5.1 BOM/locale)
# ==============================================================================
function Decode-Utf8Base64 {
    param([Parameter(Mandatory = $true)][string]$Base64)
    return [System.Text.Encoding]::UTF8.GetString([System.Convert]::FromBase64String($Base64))
}

# "chto ty uznal o moyom kompyutere?"
$RuQuestionPc = Decode-Utf8Base64 "0YfRgtC+INGC0Ysg0YPQt9C90LDQuyDQviDQvNC+0ZHQvCDQutC+0LzQv9GM0Y7RgtC10YDQtT8="
# "v chyom ty somnevaeshsya?"
$RuQuestionDoubts = Decode-Utf8Base64 "0LIg0YfRkdC8INGC0Ysg0YHQvtC80L3QtdCy0LDQtdGI0YzRgdGPPw=="
# "DNS ispolzuyetsya dlya preobrazovaniya domennykh imyon v IP-adresa"
$RuClaimDns = Decode-Utf8Base64 "RE5TINC40YHQv9C+0LvRjNC30YPQtdGC0YHRjyDQtNC70Y8g0L/RgNC10L7QsdGA0LDQt9C+0LLQsNC90LjRjyDQtNC+0LzQtdC90L3Ri9GFINC40LzRkdC9INCyIElQLdCw0LTRgNC10YHQsA=="

# ==============================================================================
# Assertion Tracking Helpers
# ==============================================================================
$script:Results = New-Object System.Collections.ArrayList
$script:FailCount = 0
$script:WarnCount = 0
$script:StateEndpoint = $null

function Record-Check {
    param(
        [Parameter(Mandatory = $true)][string]$Name,
        [Parameter(Mandatory = $true)][bool]$Passed,
        [string]$Detail = ""
    )
    $status = if ($Passed) { "PASS" } else { "FAIL" }
    $color = if ($Passed) { "Green" } else { "Red" }
    if (-not $Passed) { $script:FailCount++ }
    $null = $script:Results.Add([PSCustomObject]@{
        Status = $status
        Name   = $Name
        Detail = $Detail
    })
    $msg = "[$status] $Name"
    if (-not [string]::IsNullOrWhiteSpace($Detail)) {
        $msg = "$msg -- $Detail"
    }
    Write-Host $msg -ForegroundColor $color
}

function Record-Warn {
    param(
        [Parameter(Mandatory = $true)][string]$Name,
        [string]$Detail = ""
    )
    $script:WarnCount++
    $null = $script:Results.Add([PSCustomObject]@{
        Status = "WARN"
        Name   = $Name
        Detail = $Detail
    })
    Write-Host "[WARN] $Name -- $Detail" -ForegroundColor Yellow
}

function Write-Section {
    param([string]$Title)
    Write-Host ""
    Write-Host "=== $Title ===" -ForegroundColor Cyan
}

# ==============================================================================
# Safe UTF-8 HTTP Client for Windows PowerShell 5.1 (No IE engine, No ANSI mangling)
# ==============================================================================
function Invoke-MuqaHttp {
    param(
        [Parameter(Mandatory = $true)][string]$Method,
        [Parameter(Mandatory = $true)][string]$Path,
        [AllowNull()][object]$RawBody = $null,
        [string]$ContentType = "application/json; charset=utf-8",
        [int]$TimeoutMs = 30000
    )

    $url = "$BaseUrl$Path"
    $req = [System.Net.HttpWebRequest]::Create($url)
    $req.Method = $Method
    $req.Timeout = $TimeoutMs
    $req.ReadWriteTimeout = $TimeoutMs
    $req.KeepAlive = $false

    if ($Method -ne "GET" -and $Method -ne "HEAD" -and $null -ne $RawBody) {
        $bytes = [System.Text.Encoding]::UTF8.GetBytes([string]$RawBody)
        $req.ContentType = $ContentType
        $req.ContentLength = $bytes.Length
        $reqStream = $req.GetRequestStream()
        try {
            $reqStream.Write($bytes, 0, $bytes.Length)
        } finally {
            $reqStream.Dispose()
        }
    } elseif ($Method -eq "POST") {
        $req.ContentLength = 0
    }

    $statusCode = 0
    $respContentType = ""
    $bodyText = ""
    $transportError = $null

    try {
        $resp = [System.Net.HttpWebResponse]$req.GetResponse()
        try {
            $statusCode = [int]$resp.StatusCode
            $respContentType = [string]$resp.ContentType
            $stream = $resp.GetResponseStream()
            if ($null -ne $stream) {
                $reader = New-Object System.IO.StreamReader($stream, [System.Text.Encoding]::UTF8)
                try {
                    $bodyText = $reader.ReadToEnd()
                } finally {
                    $reader.Dispose()
                }
            }
        } finally {
            $resp.Dispose()
        }
    } catch [System.Net.WebException] {
        $we = $_.Exception
        if ($null -ne $we.Response) {
            $errResp = [System.Net.HttpWebResponse]$we.Response
            try {
                $statusCode = [int]$errResp.StatusCode
                $respContentType = [string]$errResp.ContentType
                $stream = $errResp.GetResponseStream()
                if ($null -ne $stream) {
                    $reader = New-Object System.IO.StreamReader($stream, [System.Text.Encoding]::UTF8)
                    try {
                        $bodyText = $reader.ReadToEnd()
                    } finally {
                        $reader.Dispose()
                    }
                }
            } finally {
                $errResp.Dispose()
            }
        } else {
            $transportError = $we.Message
        }
    } catch {
        $transportError = $_.Exception.Message
    }

    $parsedJson = $null
    if (-not [string]::IsNullOrWhiteSpace($bodyText)) {
        try {
            $parsedJson = $bodyText | ConvertFrom-Json
        } catch {
            $parsedJson = $null
        }
    }

    return [PSCustomObject]@{
        StatusCode     = $statusCode
        ContentType    = $respContentType
        BodyText       = $bodyText
        Json           = $parsedJson
        TransportError = $transportError
    }
}

function Invoke-MuqaPostJson {
    param(
        [Parameter(Mandatory = $true)][string]$Path,
        [Parameter(Mandatory = $true)][hashtable]$Payload,
        [int]$TimeoutMs = 30000
    )
    $json = $Payload | ConvertTo-Json -Depth 6 -Compress
    return Invoke-MuqaHttp -Method "POST" -Path $Path -RawBody $json -TimeoutMs $TimeoutMs
}

# ==============================================================================
# State & Schema Extraction Helpers (handles nested snapshot or flat state)
# ==============================================================================
function Has-Prop {
    param($Obj, [string]$PropName)
    if ($null -eq $Obj) { return $false }
    return ($null -ne $Obj.PSObject.Properties[$PropName])
}

function Get-MuqaState {
    if ($null -ne $script:StateEndpoint) {
        return Invoke-MuqaHttp -Method "GET" -Path $script:StateEndpoint -TimeoutMs 15000
    }
    foreach ($candidate in @("/api/state", "/api/snapshot")) {
        $res = Invoke-MuqaHttp -Method "GET" -Path $candidate -TimeoutMs 15000
        if ($res.StatusCode -eq 200 -and $null -ne $res.Json) {
            $script:StateEndpoint = $candidate
            return $res
        }
    }
    return Invoke-MuqaHttp -Method "GET" -Path "/api/state" -TimeoutMs 15000
}

function Extract-Snapshot {
    param($StateJson)
    if ($null -eq $StateJson) { return $null }
    if (Has-Prop $StateJson "snapshot") { return $StateJson.snapshot }
    return $StateJson
}

function Extract-Stats {
    param($StateJson)
    $snap = Extract-Snapshot $StateJson
    if ($null -eq $snap) { return $null }
    if (Has-Prop $snap "stats") { return $snap.stats }
    if (Has-Prop $StateJson "stats") { return $StateJson.stats }
    return $snap
}

function Extract-Mode {
    param($StateJson)
    if ($null -eq $StateJson) { return "" }
    if (Has-Prop $StateJson "mode") { return [string]$StateJson.mode }
    if (Has-Prop $StateJson "engine_mode") { return [string]$StateJson.engine_mode }
    if (Has-Prop $StateJson "status") {
        if ($StateJson.status -is [string]) { return $StateJson.status }
        if (Has-Prop $StateJson.status "mode") { return [string]$StateJson.status.mode }
    }
    return ""
}

function Extract-ArrayProp {
    param($StateJson, [string]$PropName)
    $snap = Extract-Snapshot $StateJson
    if ($null -ne $snap -and (Has-Prop $snap $PropName) -and $null -ne $snap.$PropName) {
        return $snap.$PropName
    }
    if ($null -ne $StateJson -and (Has-Prop $StateJson $PropName) -and $null -ne $StateJson.$PropName) {
        return $StateJson.$PropName
    }
    return @()
}

function Remove-TempDbFiles {
    param([string]$BaseDbPath)
    foreach ($suffix in @("", "-wal", "-shm")) {
        $p = "$BaseDbPath$suffix"
        if (Test-Path -LiteralPath $p) {
            try {
                Remove-Item -LiteralPath $p -Force -ErrorAction Stop
            } catch {
                Write-Host "[WARN] Could not remove temp file ${p}: $($_.Exception.Message)" -ForegroundColor Yellow
            }
        }
    }
}

function Assert-ServerStillAlive {
    param([string]$Context)
    $h = Invoke-MuqaHttp -Method "GET" -Path "/api/health" -TimeoutMs 5000
    $alive = ($h.StatusCode -eq 200 -and $null -ne $h.Json -and (Has-Prop $h.Json "ok") -and ($h.Json.ok -eq $true))
    Record-Check -Name "Server alive after $Context" -Passed $alive -Detail ("HTTP=$($h.StatusCode), err=$($h.TransportError)")
    return $alive
}

# ==============================================================================
# Main E2E Execution
# ==============================================================================
Write-Host "KORTA-MUQA Swiss-Watch E2E & Stress Verification" -ForegroundColor White
Write-Host "  Binary : $BinaryPath"
Write-Host "  Port   : $Port"
Write-Host "  DB     : $DbPath"

# Pre-clean any leftover temp DB and log files
Remove-TempDbFiles -BaseDbPath $DbPath
foreach ($logFile in @($StdoutLog, $StderrLog)) {
    if (Test-Path -LiteralPath $logFile) { Remove-Item -LiteralPath $logFile -Force -ErrorAction SilentlyContinue }
}

$serverProc = $null
$prevPort = $env:MUQA_PORT
$prevDb = $env:MUQA_DB_PATH

try {
    # --------------------------------------------------------------------------
    # 1. Start muqa-server.exe & Wait for /api/health
    # --------------------------------------------------------------------------
    Write-Section "1. Server Launch & Health Check"
    $env:MUQA_PORT = "$Port"
    $env:MUQA_DB_PATH = $DbPath
    try {
        $serverProc = Start-Process -FilePath $BinaryPath `
            -WorkingDirectory $RepoRoot `
            -RedirectStandardOutput $StdoutLog `
            -RedirectStandardError $StderrLog `
            -NoNewWindow `
            -PassThru
        # Cache Process.Handle so Windows PowerShell 5.1 always populates ExitCode after WaitForExit
        $null = $serverProc.Handle
    } finally {
        if ($null -eq $prevPort) { Remove-Item Env:\MUQA_PORT -ErrorAction SilentlyContinue } else { $env:MUQA_PORT = $prevPort }
        if ($null -eq $prevDb) { Remove-Item Env:\MUQA_DB_PATH -ErrorAction SilentlyContinue } else { $env:MUQA_DB_PATH = $prevDb }
    }

    $healthy = $false
    $healthDetail = ""
    $deadline = (Get-Date).AddSeconds(15)
    while ((Get-Date) -lt $deadline) {
        if ($serverProc.HasExited) {
            $healthDetail = "Process exited prematurely with code $($serverProc.ExitCode)"
            break
        }
        $h = Invoke-MuqaHttp -Method "GET" -Path "/api/health" -TimeoutMs 2000
        if ($h.StatusCode -eq 200 -and $null -ne $h.Json -and (Has-Prop $h.Json "ok") -and ($h.Json.ok -eq $true)) {
            $healthy = $true
            $healthDetail = "PID=$($serverProc.Id), body=$($h.BodyText)"
            break
        }
        Start-Sleep -Milliseconds 250
    }
    Record-Check -Name "Server starts & GET /api/health returns ok==true" -Passed $healthy -Detail $healthDetail
    if (-not $healthy) {
        throw "Server failed health check; aborting remaining E2E checks."
    }

    # --------------------------------------------------------------------------
    # 2. Zero-Knowledge Genesis Verification
    # --------------------------------------------------------------------------
    Write-Section "2. Zero-Knowledge Genesis"
    $stRes = Get-MuqaState
    Record-Check -Name "State endpoint responds HTTP 200 JSON" -Passed ($stRes.StatusCode -eq 200 -and $null -ne $stRes.Json) -Detail ("endpoint=$($script:StateEndpoint), HTTP=$($stRes.StatusCode)")
    $stats0 = Extract-Stats $stRes.Json
    $mode0 = Extract-Mode $stRes.Json

    $c0 = if ($null -ne $stats0 -and (Has-Prop $stats0 "concept_count")) { [int]$stats0.concept_count } else { -1 }
    $r0 = if ($null -ne $stats0 -and (Has-Prop $stats0 "relation_count")) { [int]$stats0.relation_count } else { -1 }

    Record-Check -Name "Genesis concept_count == 0" -Passed ($c0 -eq 0) -Detail "concept_count=$c0"
    Record-Check -Name "Genesis relation_count == 0" -Passed ($r0 -eq 0) -Detail "relation_count=$r0"
    Record-Check -Name "Genesis mode == 'Dormant'" -Passed ($mode0 -ceq "Dormant") -Detail "mode='$mode0'"

    # --------------------------------------------------------------------------
    # 3. Embedded Web UI Verification (GET /)
    # --------------------------------------------------------------------------
    Write-Section "3. Embedded Web UI (GET /)"
    $uiRes = Invoke-MuqaHttp -Method "GET" -Path "/" -TimeoutMs 10000
    $uiHtml = $uiRes.BodyText
    Record-Check -Name "GET / returns HTTP 200 HTML" -Passed ($uiRes.StatusCode -eq 200 -and $uiRes.ContentType -match "text/html") -Detail ("HTTP=$($uiRes.StatusCode), Content-Type='$($uiRes.ContentType)', bytes=$($uiHtml.Length)")
    if ($uiRes.ContentType -notmatch "charset\s*=\s*utf-8") {
        Record-Warn -Name "GET / Content-Type includes charset=utf-8" -Detail "Got '$($uiRes.ContentType)'"
    }
    Record-Check -Name "UI contains 'KORTA-MUQA'" -Passed ($uiHtml -match "KORTA-MUQA") -Detail "checked brand title"
    Record-Check -Name "UI contains '<canvas'" -Passed ($uiHtml -match "<canvas") -Detail "checked interactive mind-graph canvas"

    $templateBadPatterns = @("\{\{", "\{%", "TEMPLATE_ERROR", "panicked at", "RUST_BACKTRACE")
    $foundBad = @()
    foreach ($pat in $templateBadPatterns) {
        if ($uiHtml -match $pat) { $foundBad += $pat }
    }
    $hasClosingHtml = ($uiHtml -match "</html>")
    Record-Check -Name "UI has zero raw template/panic errors & complete HTML" -Passed ($foundBad.Count -eq 0 -and $hasClosingHtml) -Detail ("bad_matches=$($foundBad -join ','), has_closing_html=$hasClosingHtml")

    # --------------------------------------------------------------------------
    # 4. Phase 1 Read-Only PC Introspection (scan_pc)
    # --------------------------------------------------------------------------
    Write-Section "4. Phase 1: Read-Only PC Introspection (scan_pc)"
    $scanAct = Invoke-MuqaPostJson -Path "/api/action" -Payload @{ action = "scan_pc" } -TimeoutMs 30000
    Record-Check -Name "POST /api/action scan_pc accepted" -Passed ($scanAct.StatusCode -ge 200 -and $scanAct.StatusCode -lt 300) -Detail ("HTTP=$($scanAct.StatusCode)")

    $scanOk = $false
    $scanStats = $null
    $scanStateJson = $null
    $scanDeadline = (Get-Date).AddSeconds(30)
    while ((Get-Date) -lt $scanDeadline) {
        $s = Get-MuqaState
        if ($s.StatusCode -eq 200 -and $null -ne $s.Json) {
            $st = Extract-Stats $s.Json
            $m = Extract-Mode $s.Json
            $cc = if ($null -ne $st -and (Has-Prop $st "concept_count")) { [int]$st.concept_count } else { 0 }
            $vf = if ($null -ne $st -and (Has-Prop $st "verified_facts")) { [int]$st.verified_facts } else { 0 }
            $scanStats = $st
            $scanStateJson = $s.Json
            if ($cc -ge 10 -and $vf -ge 5 -and ($m -notmatch "Scan")) {
                $scanOk = $true
                break
            }
        }
        Start-Sleep -Milliseconds 500
    }
    # If mode stayed labeled Scanning or finished right at threshold, check final numbers
    if (-not $scanOk -and $null -ne $scanStats) {
        $ccFinal = if (Has-Prop $scanStats "concept_count") { [int]$scanStats.concept_count } else { 0 }
        $vfFinal = if (Has-Prop $scanStats "verified_facts") { [int]$scanStats.verified_facts } else { 0 }
        if ($ccFinal -ge 10 -and $vfFinal -ge 5) { $scanOk = $true }
    }

    $cScan = if ($null -ne $scanStats -and (Has-Prop $scanStats "concept_count")) { [int]$scanStats.concept_count } else { 0 }
    $rScan = if ($null -ne $scanStats -and (Has-Prop $scanStats "relation_count")) { [int]$scanStats.relation_count } else { 0 }
    $vfScan = if ($null -ne $scanStats -and (Has-Prop $scanStats "verified_facts")) { [int]$scanStats.verified_facts } else { 0 }
    $evScan = if ($null -ne $scanStats -and (Has-Prop $scanStats "evidence_count")) { [int]$scanStats.evidence_count } else { 0 }

    Record-Check -Name "Phase 1 scan_pc yields concept_count >= 10 and verified_facts >= 5" -Passed $scanOk -Detail ("concepts=$cScan, relations=$rScan, verified_facts=$vfScan, evidence=$evScan")

    # --------------------------------------------------------------------------
    # 5. Curiosity Queue Verification
    # --------------------------------------------------------------------------
    Write-Section "5. Active Inference Curiosity Queue"
    $queue = @(Extract-ArrayProp -StateJson $scanStateJson -PropName "curiosity_queue")
    $topTopics = ($queue | Select-Object -First 5 | ForEach-Object {
        if (Has-Prop $_ "display_name") { "$($_.display_name)($([Math]::Round([double]$_.priority_score, 2)))" } else { "$_" }
    }) -join ", "
    Record-Check -Name "Curiosity queue has >= 3 targets" -Passed ($queue.Count -ge 3) -Detail ("count=$($queue.Count); top=[$topTopics]")

    # Settle briefly so pre-web baseline has zero Phase 1 tail noise
    Start-Sleep -Milliseconds 800
    $preWebState = (Get-MuqaState).Json
    $preWebStats = Extract-Stats $preWebState
    $preWebConcepts = if ($null -ne $preWebStats -and (Has-Prop $preWebStats "concept_count")) { [int]$preWebStats.concept_count } else { $cScan }
    $preWebRelations = if ($null -ne $preWebStats -and (Has-Prop $preWebStats "relation_count")) { [int]$preWebStats.relation_count } else { $rScan }
    $preWebEvidence = if ($null -ne $preWebStats -and (Has-Prop $preWebStats "evidence_count")) { [int]$preWebStats.evidence_count } else { $evScan }
    $preWebNodes = @(Extract-ArrayProp -StateJson $preWebState -PropName "nodes")
    $preWebExplored = @($preWebNodes | Where-Object { (Has-Prop $_ "explored_web") -and ($_.explored_web -eq $true) }).Count

    # --------------------------------------------------------------------------
    # 6. Phase 2 Live Open-Web Exploration (start_web -> ~14s -> pause)
    # --------------------------------------------------------------------------
    Write-Section "6. Phase 2: Live Open-Web Exploration (start_web for ${WebExploreSeconds}s -> pause)"
    $webAct = Invoke-MuqaPostJson -Path "/api/action" -Payload @{ action = "start_web" } -TimeoutMs 15000
    Record-Check -Name "POST /api/action start_web accepted" -Passed ($webAct.StatusCode -ge 200 -and $webAct.StatusCode -lt 300) -Detail ("HTTP=$($webAct.StatusCode)")

    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $postWebState = $preWebState
    $exploredNow = $preWebExplored
    $maxWaitSec = [Math]::Max($WebExploreSeconds, 14)

    while ($sw.Elapsed.TotalSeconds -lt $maxWaitSec) {
        Start-Sleep -Seconds 2
        $s = Get-MuqaState
        if ($s.StatusCode -eq 200 -and $null -ne $s.Json) {
            $postWebState = $s.Json
            $st = Extract-Stats $postWebState
            $nodesNow = @(Extract-ArrayProp -StateJson $postWebState -PropName "nodes")
            $exploredNow = @($nodesNow | Where-Object { (Has-Prop $_ "explored_web") -and ($_.explored_web -eq $true) }).Count
            $mNow = Extract-Mode $postWebState
            Write-Host ("  [t={0:N1}s] mode={1} concepts={2} relations={3} evidence={4} web_explored={5}" -f $sw.Elapsed.TotalSeconds, $mNow, $st.concept_count, $st.relation_count, $st.evidence_count, $exploredNow) -ForegroundColor DarkGray
        }
    }

    # Short grace window (up to +8s) ONLY if first cold TLS web request is still mid-flight
    $graceEnd = $maxWaitSec + 8
    while ($exploredNow -le $preWebExplored -and $sw.Elapsed.TotalSeconds -lt $graceEnd) {
        Start-Sleep -Seconds 2
        $s = Get-MuqaState
        if ($s.StatusCode -eq 200 -and $null -ne $s.Json) {
            $postWebState = $s.Json
            $nodesNow = @(Extract-ArrayProp -StateJson $postWebState -PropName "nodes")
            $exploredNow = @($nodesNow | Where-Object { (Has-Prop $_ "explored_web") -and ($_.explored_web -eq $true) }).Count
        }
    }

    $pauseAct = Invoke-MuqaPostJson -Path "/api/action" -Payload @{ action = "pause" } -TimeoutMs 15000
    Record-Check -Name "POST /api/action pause accepted" -Passed ($pauseAct.StatusCode -ge 200 -and $pauseAct.StatusCode -lt 300) -Detail ("HTTP=$($pauseAct.StatusCode)")

    Start-Sleep -Milliseconds 600
    $afterPauseRes = Get-MuqaState
    if ($afterPauseRes.StatusCode -eq 200 -and $null -ne $afterPauseRes.Json) {
        $postWebState = $afterPauseRes.Json
    }
    $postWebStats = Extract-Stats $postWebState
    $postWebNodes = @(Extract-ArrayProp -StateJson $postWebState -PropName "nodes")
    $postWebExplored = @($postWebNodes | Where-Object { (Has-Prop $_ "explored_web") -and ($_.explored_web -eq $true) }).Count
    $postWebRelations = [int]$postWebStats.relation_count
    $postWebEvidence = [int]$postWebStats.evidence_count
    $postWebConcepts = [int]$postWebStats.concept_count

    $webExploredDelta = $postWebExplored - $preWebExplored
    $factsIncreased = ($postWebRelations -gt $preWebRelations) -or ($postWebEvidence -gt $preWebEvidence)

    Record-Check -Name "Open-web exploration explored >= 1 concept" -Passed ($webExploredDelta -ge 1) -Detail ("explored_web: $preWebExplored -> $postWebExplored (elapsed $([Math]::Round($sw.Elapsed.TotalSeconds, 1))s)")
    Record-Check -Name "Open-web exploration increased facts/evidence" -Passed $factsIncreased -Detail ("concepts: $preWebConcepts->$postWebConcepts, relations: $preWebRelations->$postWebRelations, evidence: $preWebEvidence->$postWebEvidence")

    # --------------------------------------------------------------------------
    # 7. Dream Cycle Consolidation
    # --------------------------------------------------------------------------
    Write-Section "7. Dream Cycle Consolidation (dream)"
    $dreamAct = Invoke-MuqaPostJson -Path "/api/action" -Payload @{ action = "dream" } -TimeoutMs 25000
    Record-Check -Name "POST /api/action dream accepted" -Passed ($dreamAct.StatusCode -ge 200 -and $dreamAct.StatusCode -lt 300) -Detail ("HTTP=$($dreamAct.StatusCode)")

    $dreamOk = $false
    $dreamCycles = 0
    $dreamReports = @()
    $dreamDeadline = (Get-Date).AddSeconds(20)
    while ((Get-Date) -lt $dreamDeadline) {
        $s = Get-MuqaState
        if ($s.StatusCode -eq 200 -and $null -ne $s.Json) {
            $st = Extract-Stats $s.Json
            $dreamCycles = if ($null -ne $st -and (Has-Prop $st "dream_cycles")) { [int]$st.dream_cycles } else { 0 }
            $dreamReports = @(Extract-ArrayProp -StateJson $s.Json -PropName "dream_reports")
            if ($dreamCycles -ge 1 -and $dreamReports.Count -ge 1) {
                $dreamOk = $true
                break
            }
        }
        Start-Sleep -Milliseconds 400
    }
    $dreamSummary = if ($dreamReports.Count -ge 1 -and (Has-Prop $dreamReports[0] "summary")) {
        $r = $dreamReports[0]
        "pruned=$($r.pruned_noise), strengthened=$($r.strengthened_links), deduced=$($r.deduced_relations), abstractions=$($r.abstractions_created)"
    } else {
        "none"
    }
    Record-Check -Name "Dream cycle yields dream_cycles >= 1 & dream_reports.Count >= 1" -Passed $dreamOk -Detail ("dream_cycles=$dreamCycles, reports=$($dreamReports.Count), latest=[$dreamSummary]")

    # --------------------------------------------------------------------------
    # 8. Russian Q&A & Adversarial Stress Tests (POST /api/ask)
    # --------------------------------------------------------------------------
    Write-Section "8. Russian Q&A & Adversarial Resilience (POST /api/ask)"

    # 8a: PC knowledge question in Russian
    $askPc = Invoke-MuqaPostJson -Path "/api/ask" -Payload @{ question = $RuQuestionPc } -TimeoutMs 20000
    $askPcAnswer = if ($null -ne $askPc.Json -and (Has-Prop $askPc.Json "answer")) { [string]$askPc.Json.answer } else { "" }
    $askPcProof = @(if ($null -ne $askPc.Json -and (Has-Prop $askPc.Json "proof_chain") -and $null -ne $askPc.Json.proof_chain) { $askPc.Json.proof_chain })
    $askPcConf = if ($null -ne $askPc.Json -and (Has-Prop $askPc.Json "confidence")) { [double]$askPc.Json.confidence } else { -1.0 }
    $hasCyrillicPc = ($askPcAnswer -match "[\u0400-\u04FF]")
    $confValidPc = (-not [double]::IsNaN($askPcConf)) -and ($askPcConf -ge 0.0) -and ($askPcConf -le 1.0)

    Record-Check -Name "Russian Q&A (PC knowledge) returns Russian answer with proof_chain" `
        -Passed ($askPc.StatusCode -eq 200 -and -not [string]::IsNullOrWhiteSpace($askPcAnswer) -and $hasCyrillicPc -and $askPcProof.Count -ge 1 -and $confValidPc) `
        -Detail ("HTTP=$($askPc.StatusCode), answer_len=$($askPcAnswer.Length), cyrillic=$hasCyrillicPc, proof_steps=$($askPcProof.Count), conf=$([Math]::Round($askPcConf, 3))")

    # 8b: Epistemic doubts question in Russian
    $askDoubts = Invoke-MuqaPostJson -Path "/api/ask" -Payload @{ question = $RuQuestionDoubts } -TimeoutMs 20000
    $askDoubtsAnswer = if ($null -ne $askDoubts.Json -and (Has-Prop $askDoubts.Json "answer")) { [string]$askDoubts.Json.answer } else { "" }
    $askDoubtsConf = if ($null -ne $askDoubts.Json -and (Has-Prop $askDoubts.Json "confidence")) { [double]$askDoubts.Json.confidence } else { -1.0 }
    $confValidDoubts = (-not [double]::IsNaN($askDoubtsConf)) -and ($askDoubtsConf -ge 0.0) -and ($askDoubtsConf -le 1.0)

    Record-Check -Name "Russian Q&A (epistemic doubts) returns valid non-empty response" `
        -Passed ($askDoubts.StatusCode -eq 200 -and -not [string]::IsNullOrWhiteSpace($askDoubtsAnswer) -and $confValidDoubts) `
        -Detail ("HTTP=$($askDoubts.StatusCode), answer_len=$($askDoubtsAnswer.Length), conf=$([Math]::Round($askDoubtsConf, 3))")

    # 8c: Adversarial malformed / empty / UTF-8 boundary stress inputs
    $malformedRes = Invoke-MuqaHttp -Method "POST" -Path "/api/ask" -RawBody "{ not valid json" -TimeoutMs 10000
    Record-Check -Name "Malformed JSON to /api/ask handled gracefully (no 5xx/crash)" `
        -Passed ($null -eq $malformedRes.TransportError -and $malformedRes.StatusCode -ge 200 -and $malformedRes.StatusCode -lt 500) `
        -Detail ("HTTP=$($malformedRes.StatusCode), err=$($malformedRes.TransportError)")

    $emptyBodyRes = Invoke-MuqaHttp -Method "POST" -Path "/api/ask" -RawBody "" -TimeoutMs 10000
    Record-Check -Name "Empty body to /api/ask handled gracefully (no 5xx/crash)" `
        -Passed ($null -eq $emptyBodyRes.TransportError -and $emptyBodyRes.StatusCode -ge 200 -and $emptyBodyRes.StatusCode -lt 500) `
        -Detail ("HTTP=$($emptyBodyRes.StatusCode), err=$($emptyBodyRes.TransportError)")

    $emptyObjRes = Invoke-MuqaHttp -Method "POST" -Path "/api/ask" -RawBody "{}" -TimeoutMs 10000
    Record-Check -Name "Empty JSON {} to /api/ask handled gracefully (no 5xx/crash)" `
        -Passed ($null -eq $emptyObjRes.TransportError -and $emptyObjRes.StatusCode -ge 200 -and $emptyObjRes.StatusCode -lt 500) `
        -Detail ("HTTP=$($emptyObjRes.StatusCode), err=$($emptyObjRes.TransportError)")

    $emptyQRes = Invoke-MuqaPostJson -Path "/api/ask" -Payload @{ question = "" } -TimeoutMs 10000
    Record-Check -Name "Empty question to /api/ask handled gracefully (no 5xx/crash)" `
        -Passed ($null -eq $emptyQRes.TransportError -and $emptyQRes.StatusCode -ge 200 -and $emptyQRes.StatusCode -lt 500) `
        -Detail ("HTTP=$($emptyQRes.StatusCode), err=$($emptyQRes.TransportError)")

    $rocket = [char]::ConvertFromUtf32(0x1F680)
    $longStressQ = "$RuClaimDns $rocket <script>alert(1)</script> " + (($RuQuestionPc + " ") * 25)
    $stressQRes = Invoke-MuqaPostJson -Path "/api/ask" -Payload @{ question = $longStressQ } -TimeoutMs 15000
    Record-Check -Name "Long Cyrillic+emoji+XSS stress question handled without UTF-8 panic" `
        -Passed ($null -eq $stressQRes.TransportError -and $stressQRes.StatusCode -eq 200 -and $null -ne $stressQRes.Json) `
        -Detail ("HTTP=$($stressQRes.StatusCode), len=$($longStressQ.Length), err=$($stressQRes.TransportError)")

    $null = Assert-ServerStillAlive -Context "adversarial /api/ask tests"

    # --------------------------------------------------------------------------
    # 9. Truth Mode Claim Verification (POST /api/verify_claim)
    # --------------------------------------------------------------------------
    Write-Section "9. Truth Mode Claim Verification (POST /api/verify_claim)"
    $verifyRes = Invoke-MuqaPostJson -Path "/api/verify_claim" -Payload @{ claim = $RuClaimDns } -TimeoutMs 45000
    $vAnswer = if ($null -ne $verifyRes.Json -and (Has-Prop $verifyRes.Json "answer")) { [string]$verifyRes.Json.answer } else { "" }
    $vStatus = if ($null -ne $verifyRes.Json -and (Has-Prop $verifyRes.Json "status")) { [string]$verifyRes.Json.status } else { "" }
    $vConf = if ($null -ne $verifyRes.Json -and (Has-Prop $verifyRes.Json "confidence")) { [double]$verifyRes.Json.confidence } else { -1.0 }
    $vProof = @(if ($null -ne $verifyRes.Json -and (Has-Prop $verifyRes.Json "proof_chain") -and $null -ne $verifyRes.Json.proof_chain) { $verifyRes.Json.proof_chain })
    $validStatuses = @("VerifiedFact", "StrongBelief", "Hypothesis", "ContestedConflict", "Refuted")
    $vOk = ($verifyRes.StatusCode -eq 200) -and (-not [string]::IsNullOrWhiteSpace($vAnswer)) -and ($validStatuses -contains $vStatus) -and ($vConf -ge 0.0) -and ($vConf -le 1.0)

    Record-Check -Name "POST /api/verify_claim returns valid Truth Mode AnswerReport" `
        -Passed $vOk `
        -Detail ("HTTP=$($verifyRes.StatusCode), status='$vStatus', conf=$([Math]::Round($vConf, 3)), proof_steps=$($vProof.Count), answer_len=$($vAnswer.Length)")

    $emptyClaimRes = Invoke-MuqaPostJson -Path "/api/verify_claim" -Payload @{ claim = "" } -TimeoutMs 10000
    Record-Check -Name "Empty claim to /api/verify_claim handled gracefully" `
        -Passed ($null -eq $emptyClaimRes.TransportError -and $emptyClaimRes.StatusCode -ge 200 -and $emptyClaimRes.StatusCode -lt 500) `
        -Detail ("HTTP=$($emptyClaimRes.StatusCode)")

    # --------------------------------------------------------------------------
    # 10. Reset-to-Zero Verification
    # --------------------------------------------------------------------------
    Write-Section "10. Clean Reset-to-Zero (POST /api/action reset)"
    $resetAct = Invoke-MuqaPostJson -Path "/api/action" -Payload @{ action = "reset" } -TimeoutMs 15000
    Record-Check -Name "POST /api/action reset accepted" -Passed ($resetAct.StatusCode -ge 200 -and $resetAct.StatusCode -lt 300) -Detail ("HTTP=$($resetAct.StatusCode)")

    $resetOk = $false
    $cAfterReset = -1
    $rAfterReset = -1
    $resetDeadline = (Get-Date).AddSeconds(10)
    while ((Get-Date) -lt $resetDeadline) {
        $s = Get-MuqaState
        if ($s.StatusCode -eq 200 -and $null -ne $s.Json) {
            $st = Extract-Stats $s.Json
            $cAfterReset = if ($null -ne $st -and (Has-Prop $st "concept_count")) { [int]$st.concept_count } else { -1 }
            $rAfterReset = if ($null -ne $st -and (Has-Prop $st "relation_count")) { [int]$st.relation_count } else { -1 }
            if ($cAfterReset -eq 0 -and $rAfterReset -eq 0) {
                $resetOk = $true
                break
            }
        }
        Start-Sleep -Milliseconds 300
    }
    Record-Check -Name "Reset returns graph cleanly to 0 concepts, 0 relations" -Passed $resetOk -Detail ("concepts=$cAfterReset, relations=$rAfterReset")

    # --------------------------------------------------------------------------
    # 11. Hardware Footprint: 0 MiB GPU VRAM (nvidia-smi) & CPU RAM
    # --------------------------------------------------------------------------
    Write-Section "11. Hardware Footprint Check (GPU 0 MiB VRAM & RAM)"
    $liveProc = Get-Process -Id $serverProc.Id -ErrorAction SilentlyContinue
    if ($null -ne $liveProc) {
        $ramMb = [Math]::Round($liveProc.WorkingSet64 / 1MB, 2)
        Write-Host ("  Process WorkingSet RAM: {0} MB (target < 40 MB)" -f $ramMb) -ForegroundColor DarkGray
        if ($ramMb -gt 40.0) {
            Record-Warn -Name "RAM footprint <= 40 MB" -Detail "WorkingSet64=${ramMb} MB (exceeds 40 MB budget)"
        } else {
            Record-Check -Name "RAM footprint <= 40 MB" -Passed $true -Detail "WorkingSet64=${ramMb} MB"
        }
    }

    $nvidiaSmi = Get-Command "nvidia-smi" -ErrorAction SilentlyContinue
    if ($null -eq $nvidiaSmi) {
        Record-Warn -Name "GPU 0 MiB VRAM check (nvidia-smi)" -Detail "nvidia-smi not found on PATH; skipped"
    } else {
        $gpuViolation = $false
        $gpuDetail = "0 MiB used by PID $($serverProc.Id) / muqa-server"

        $computeLines = @(& nvidia-smi --query-compute-apps=pid,process_name,used_gpu_memory --format=csv,noheader,nounits 2>&1)
        foreach ($line in $computeLines) {
            $text = [string]$line
            if ($text -match "\b$($serverProc.Id)\b" -or $text -match "muqa-server") {
                $parts = $text -split ","
                $memVal = if ($parts.Count -ge 3) { $parts[2].Trim() } else { "unknown" }
                if ($memVal -ne "0") {
                    $gpuViolation = $true
                    $gpuDetail = "Found in compute apps: $text"
                }
            }
        }

        $fullSmi = @(& nvidia-smi 2>&1)
        foreach ($line in $fullSmi) {
            $text = [string]$line
            if ($text -match "\b$($serverProc.Id)\b" -or $text -match "muqa-server") {
                $gpuViolation = $true
                $gpuDetail = "Found in nvidia-smi process table: $($text.Trim())"
            }
        }

        Record-Check -Name "nvidia-smi confirms 0 MiB GPU VRAM used by muqa-server" -Passed (-not $gpuViolation) -Detail $gpuDetail
    }

    # --------------------------------------------------------------------------
    # 12. Clean Shutdown (POST /api/shutdown) & Panic Log Audit
    # --------------------------------------------------------------------------
    Write-Section "12. Clean Shutdown & Stderr Panic Audit"
    $shutRes = Invoke-MuqaHttp -Method "POST" -Path "/api/shutdown" -TimeoutMs 10000
    Record-Check -Name "POST /api/shutdown accepted" -Passed ($shutRes.StatusCode -ge 200 -and $shutRes.StatusCode -lt 300 -or $null -ne $shutRes.TransportError) -Detail ("HTTP=$($shutRes.StatusCode), note=$($shutRes.TransportError)")

    $exitedCleanly = $serverProc.WaitForExit(10000)
    $exitCode = if ($exitedCleanly) { $serverProc.ExitCode } else { -999 }
    Record-Check -Name "muqa-server exits cleanly after /api/shutdown" -Passed ($exitedCleanly -and $exitCode -eq 0) -Detail ("exited=$exitedCleanly, exit_code=$exitCode")

    # Verify stderr contains ZERO Rust panics
    $stderrText = if (Test-Path -LiteralPath $StderrLog) { Get-Content -LiteralPath $StderrLog -Raw -ErrorAction SilentlyContinue } else { "" }
    $hasPanic = (-not [string]::IsNullOrEmpty($stderrText)) -and ($stderrText -match "panicked at|thread '.*' panicked")
    $panicDetail = if ($hasPanic) { "PANIC DETECTED in $StderrLog" } else { "stderr clean" }
    Record-Check -Name "Zero Rust panics in server stderr log" -Passed (-not $hasPanic) -Detail $panicDetail
    if ($hasPanic) {
        Write-Host "--- STDERR EXCERPT ---" -ForegroundColor Red
        Write-Host $stderrText -ForegroundColor Red
    }

} catch {
    Record-Check -Name "Unhandled E2E Harness Exception" -Passed $false -Detail $_.Exception.Message
} finally {
    if ($null -ne $serverProc -and -not $serverProc.HasExited) {
        Write-Host "[CLEANUP] Terminating lingering muqa-server.exe (PID=$($serverProc.Id))..." -ForegroundColor Yellow
        try {
            Stop-Process -Id $serverProc.Id -Force -ErrorAction SilentlyContinue
            $null = $serverProc.WaitForExit(3000)
        } catch {
            # Ignore cleanup errors
        }
    }

    if (-not $KeepDb) {
        Remove-TempDbFiles -BaseDbPath $DbPath
        $dbStillExists = (Test-Path -LiteralPath $DbPath)
        Record-Check -Name "Temporary E2E DB cleaned up" -Passed (-not $dbStillExists) -Detail $DbPath
    }

    if ($script:FailCount -eq 0) {
        foreach ($logFile in @($StdoutLog, $StderrLog)) {
            if (Test-Path -LiteralPath $logFile) { Remove-Item -LiteralPath $logFile -Force -ErrorAction SilentlyContinue }
        }
    } else {
        Write-Host "[DIAGNOSTICS] Preserved server logs due to failures:" -ForegroundColor Yellow
        Write-Host "  STDOUT: $StdoutLog" -ForegroundColor Yellow
        Write-Host "  STDERR: $StderrLog" -ForegroundColor Yellow
        if (Test-Path -LiteralPath $StderrLog) {
            $errContent = Get-Content -LiteralPath $StderrLog -Raw -ErrorAction SilentlyContinue
            if (-not [string]::IsNullOrWhiteSpace($errContent)) {
                Write-Host "--- SERVER STDERR ---" -ForegroundColor DarkYellow
                Write-Host $errContent -ForegroundColor DarkYellow
            }
        }
    }
}

# ==============================================================================
# Final Summary Report
# ==============================================================================
Write-Host ""
Write-Host "============================================================" -ForegroundColor Cyan
$passCount = @($script:Results | Where-Object { $_.Status -eq "PASS" }).Count
Write-Host ("KORTA-MUQA E2E SUMMARY: {0} PASS | {1} FAIL | {2} WARN" -f $passCount, $script:FailCount, $script:WarnCount) -ForegroundColor $(if ($script:FailCount -eq 0) { "Green" } else { "Red" })
Write-Host "============================================================" -ForegroundColor Cyan

if ($script:FailCount -gt 0) {
    exit 1
}
exit 0
