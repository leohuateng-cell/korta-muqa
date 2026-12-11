#Requires -Version 5.1
<#
.SYNOPSIS
    KORTA-MUQA v1.0 Product Launch Swiss-Watch E2E & Benchmark Verification Suite.
    Tests:
      1. Live muqa-mcp.exe JSON-RPC 2.0 over stdio (all 7 MCP tools + contradictions + adversarial errors + zero stdout pollution)
      2. Concurrent Shared-SQLite-WAL (muqa-mcp.exe + muqa-server.exe simultaneously on the SAME temp DB)
      3. REST API v1 (/api/v1/remember, /api/v1/recall, /api/v1/contradictions, /api/v1/forget) + Live Recall Benchmark (p50/p95)
      4. Hardware footprint (< 60 MB RAM, 0 MiB GPU VRAM via nvidia-smi) + Clean Shutdown (ExitCode == 0)

.NOTES
    Windows PowerShell 5.1 compatible. Pure ASCII source (UTF-8 Russian payloads decoded from verified Base64).
    Strictly isolated on MUQA_PORT=17777 and temporary SQLite DB in %TEMP% -- NEVER touches port 7777 or user DB.
#>

param(
    [string]$ServerBinary = "",
    [string]$McpBinary = "",
    [int]$Port = 17777,
    [string]$DbPath = "",
    [string]$ReportJsonPath = "",
    [switch]$KeepDb
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"
try { [Console]::OutputEncoding = [System.Text.Encoding]::UTF8 } catch {}

# ==============================================================================
# Paths & Defaults
# ==============================================================================
$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$RepoRoot = Split-Path -Parent $ScriptDir

if ([string]::IsNullOrWhiteSpace($ServerBinary)) {
    $debugSrv = Join-Path $RepoRoot "target\debug\muqa-server.exe"
    $relSrv = Join-Path $RepoRoot "target\release\muqa-server.exe"
    if (Test-Path -LiteralPath $debugSrv) { $ServerBinary = $debugSrv }
    elseif (Test-Path -LiteralPath $relSrv) { $ServerBinary = $relSrv }
    else { $ServerBinary = $debugSrv }
}
if ([string]::IsNullOrWhiteSpace($McpBinary)) {
    $debugMcp = Join-Path $RepoRoot "target\debug\muqa-mcp.exe"
    $relMcp = Join-Path $RepoRoot "target\release\muqa-mcp.exe"
    if (Test-Path -LiteralPath $debugMcp) { $McpBinary = $debugMcp }
    elseif (Test-Path -LiteralPath $relMcp) { $McpBinary = $relMcp }
    else { $McpBinary = $debugMcp }
}
if ([string]::IsNullOrWhiteSpace($DbPath)) {
    $DbPath = Join-Path $env:TEMP ("muqa_v1_audit_" + $Port + ".db")
}
if ([string]::IsNullOrWhiteSpace($ReportJsonPath)) {
    $ReportJsonPath = Join-Path $env:TEMP ("muqa_v1_audit_report_" + $Port + ".json")
}

$BaseUrl = "http://127.0.0.1:$Port"
$ServerStdoutLog = Join-Path $env:TEMP ("muqa_v1_srv_stdout_" + $Port + ".log")
$ServerStderrLog = Join-Path $env:TEMP ("muqa_v1_srv_stderr_" + $Port + ".log")
$Utf8NoBom = New-Object System.Text.UTF8Encoding($false)

# ==============================================================================
# Verified Base64 UTF-8 Russian Payloads (Pure ASCII Script Source)
# ==============================================================================
function Decode-Utf8B64 {
    param([Parameter(Mandatory = $true)][string]$B64)
    return [System.Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($B64))
}

$TxtRemPos       = Decode-Utf8B64 "U21hcnRTdG9jayDQuNGB0L/QvtC70YzQt9GD0LXRgiBQb3N0Z3JlU1FM"
$TxtRemNeg       = Decode-Utf8B64 "U21hcnRTdG9jayDQvdC1INC40YHQv9C+0LvRjNC30YPQtdGCIFBvc3RncmVTUUw="
$TxtRecSmart     = Decode-Utf8B64 "0LrQsNC60LDRjyDQsdCw0LfQsCDRgyBTbWFydFN0b2NrPw=="
$TxtWalFact      = Decode-Utf8B64 "S29ydGFNdXFhINGF0YDQsNC90LjRgiDQv9Cw0LzRj9GC0Ywg0LIgU1FMaXRlIFdBTA=="
$TxtWalQuery     = Decode-Utf8B64 "0LPQtNC1IEtvcnRhTXVxYSDRhdGA0LDQvdC40YIg0L/QsNC80Y/RgtGMPw=="
$TxtRestPos      = Decode-Utf8B64 "UmVkaXMg0LjRgdC/0L7Qu9GM0LfRg9C10YLRgdGPINC00LvRjyDQutC10YjQuNGA0L7QstCw0L3QuNGPINGB0LXRgdGB0LjQuQ=="
$TxtRestNeg      = Decode-Utf8B64 "UmVkaXMg0L3QtSDQuNGB0L/QvtC70YzQt9GD0LXRgtGB0Y8g0LTQu9GPINC60LXRiNC40YDQvtCy0LDQvdC40Y8g0YHQtdGB0YHQuNC5"
$TxtRestQuery    = Decode-Utf8B64 "0LTQu9GPINGH0LXQs9C+INC40YHQv9C+0LvRjNC30YPQtdGC0YHRjyBSZWRpcz8="
$TxtUiConnectTab = Decode-Utf8B64 "0J/QvtC00LrQu9GO0YfQuNGC0Ywg0Log0JjQmA=="

# ==============================================================================
# Reporting & Utility Helpers
# ==============================================================================
$script:Results = New-Object System.Collections.ArrayList
$script:FailCount = 0
$script:WarnCount = 0
$script:AuditDetails = [ordered]@{}

function Write-Section {
    param([string]$Title)
    Write-Host ""
    Write-Host "=== $Title ===" -ForegroundColor Cyan
}

function Record-Check {
    param(
        [string]$Name,
        [bool]$Passed,
        [string]$Detail = ""
    )
    $status = if ($Passed) { "PASS" } else { "FAIL" }
    if (-not $Passed) { $script:FailCount++ }
    $null = $script:Results.Add([PSCustomObject]@{
        Status = $status
        Name   = $Name
        Detail = $Detail
    })
    $color = if ($Passed) { "Green" } else { "Red" }
    $suffix = if ([string]::IsNullOrWhiteSpace($Detail)) { "" } else { " -- $Detail" }
    Write-Host "[$status] $Name$suffix" -ForegroundColor $color
}

function Record-Warn {
    param(
        [string]$Name,
        [string]$Detail = ""
    )
    $script:WarnCount++
    $null = $script:Results.Add([PSCustomObject]@{
        Status = "WARN"
        Name   = $Name
        Detail = $Detail
    })
    $suffix = if ([string]::IsNullOrWhiteSpace($Detail)) { "" } else { " -- $Detail" }
    Write-Host "[WARN] $Name$suffix" -ForegroundColor Yellow
}

function Has-Prop {
    param($Obj, [string]$PropName)
    if ($null -eq $Obj) { return $false }
    if ($Obj -is [System.Collections.IDictionary]) { return $Obj.Contains($PropName) }
    return ($null -ne $Obj.PSObject.Properties[$PropName])
}

function Get-PropVal {
    param($Obj, [string]$PropName, $Default = $null)
    if (-not (Has-Prop $Obj $PropName)) { return $Default }
    if ($Obj -is [System.Collections.IDictionary]) { return $Obj[$PropName] }
    return $Obj.$PropName
}

function Count-Safe {
    param($Collection)
    if ($null -eq $Collection) { return 0 }
    if ($Collection -is [string]) { return 1 }
    if ($Collection -is [System.Collections.ICollection]) { return $Collection.Count }
    $c = 0
    foreach ($item in $Collection) { $c++ }
    return $c
}

function Remove-TempDbFiles {
    param([string]$BaseDbPath)
    foreach ($suffix in @("", "-wal", "-shm")) {
        $p = "$BaseDbPath$suffix"
        if (Test-Path -LiteralPath $p) {
            try { Remove-Item -LiteralPath $p -Force -ErrorAction Stop } catch {
                Write-Host "[WARN] Could not remove temp file ${p}: $($_.Exception.Message)" -ForegroundColor Yellow
            }
        }
    }
}

function Get-Percentile {
    param([double[]]$Values, [double]$Pct)
    if ($null -eq $Values -or $Values.Length -eq 0) { return -1.0 }
    $sorted = @($Values | Sort-Object)
    $idx = [int][Math]::Ceiling(($Pct / 100.0) * $sorted.Count) - 1
    if ($idx -lt 0) { $idx = 0 }
    if ($idx -ge $sorted.Count) { $idx = $sorted.Count - 1 }
    return [Math]::Round([double]$sorted[$idx], 2)
}

function Test-HasDbLocked {
    param([AllowNull()][string]$Text)
    if ([string]::IsNullOrEmpty($Text)) { return $false }
    return ($Text -match "database is locked|SQLITE_BUSY|database table is locked")
}

# ==============================================================================
# HTTP Helper (Raw UTF-8 via HttpWebRequest, PS 5.1 Safe)
# ==============================================================================
function Invoke-MuqaHttp {
    param(
        [Parameter(Mandatory = $true)][string]$Method,
        [Parameter(Mandatory = $true)][string]$Path,
        [AllowNull()][object]$Body = $null,
        [int]$TimeoutMs = 15000
    )
    $url = "$BaseUrl$Path"
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $req = [System.Net.HttpWebRequest]::Create($url)
    $req.Method = $Method
    $req.Timeout = $TimeoutMs
    $req.ReadWriteTimeout = $TimeoutMs
    $req.KeepAlive = $false

    if ($Method -ne "GET" -and $Method -ne "HEAD" -and $null -ne $Body) {
        $payloadStr = if ($Body -is [string]) { $Body } else { ($Body | ConvertTo-Json -Depth 10 -Compress) }
        $bytes = $Utf8NoBom.GetBytes($payloadStr)
        $req.ContentType = "application/json; charset=utf-8"
        $req.ContentLength = $bytes.Length
        $stream = $req.GetRequestStream()
        $stream.Write($bytes, 0, $bytes.Length)
        $stream.Dispose()
    } elseif ($Method -eq "POST") {
        $req.ContentLength = 0
    }

    $statusCode = 0
    $bodyText = ""
    $contentType = ""
    $transportErr = $null

    try {
        $resp = [System.Net.HttpWebResponse]$req.GetResponse()
        try {
            $statusCode = [int]$resp.StatusCode
            $contentType = [string]$resp.ContentType
            $reader = New-Object System.IO.StreamReader($resp.GetResponseStream(), [System.Text.Encoding]::UTF8)
            try { $bodyText = $reader.ReadToEnd() } finally { $reader.Dispose() }
        } finally {
            $resp.Dispose()
        }
    } catch [System.Net.WebException] {
        if ($null -ne $_.Exception.Response) {
            $errResp = [System.Net.HttpWebResponse]$_.Exception.Response
            try {
                $statusCode = [int]$errResp.StatusCode
                $contentType = [string]$errResp.ContentType
                $reader = New-Object System.IO.StreamReader($errResp.GetResponseStream(), [System.Text.Encoding]::UTF8)
                try { $bodyText = $reader.ReadToEnd() } finally { $reader.Dispose() }
            } finally {
                $errResp.Dispose()
            }
        } else {
            $transportErr = $_.Exception.Message
        }
    } catch {
        $transportErr = $_.Exception.Message
    }

    $sw.Stop()
    $jsonObj = $null
    if (-not [string]::IsNullOrWhiteSpace($bodyText)) {
        try { $jsonObj = $bodyText | ConvertFrom-Json } catch {}
    }

    return [PSCustomObject]@{
        StatusCode     = $statusCode
        ContentType    = $contentType
        BodyText       = $bodyText
        Json           = $jsonObj
        ElapsedMs      = [Math]::Round($sw.Elapsed.TotalMilliseconds, 2)
        TransportError = $transportErr
    }
}

# ==============================================================================
# MCP JSON-RPC 2.0 Stdio Session Helpers (Pure UTF-8 No-BOM, Single Pending Read)
# ==============================================================================
function Start-McpSession {
    param(
        [Parameter(Mandatory = $true)][string]$BinaryPath,
        [Parameter(Mandatory = $true)][string]$TargetDbPath
    )
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $BinaryPath
    $psi.WorkingDirectory = $RepoRoot
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true
    $psi.RedirectStandardInput = $true
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = [System.Text.Encoding]::UTF8
    $psi.StandardErrorEncoding = [System.Text.Encoding]::UTF8
    $psi.EnvironmentVariables["MUQA_DB_PATH"] = $TargetDbPath

    $proc = New-Object System.Diagnostics.Process
    $proc.StartInfo = $psi
    $started = $proc.Start()
    if (-not $started) {
        throw "Failed to launch MCP binary: $BinaryPath"
    }
    # Cache Handle so ExitCode is always populated in PS 5.1
    $null = $proc.Handle
    $stderrTask = $proc.StandardError.ReadToEndAsync()

    return [PSCustomObject]@{
        Proc          = $proc
        StderrTask    = $stderrTask
        PendingRead   = $null
        RawLines      = (New-Object System.Collections.ArrayList)
        NonJsonLines  = (New-Object System.Collections.ArrayList)
        NextId        = 1
    }
}

function Send-McpRawLine {
    param(
        [Parameter(Mandatory = $true)]$Session,
        [Parameter(Mandatory = $true)][string]$Line
    )
    $bytes = $Utf8NoBom.GetBytes($Line + "`n")
    $baseStream = $Session.Proc.StandardInput.BaseStream
    $baseStream.Write($bytes, 0, $bytes.Length)
    $baseStream.Flush()
}

function Read-McpLine {
    param(
        [Parameter(Mandatory = $true)]$Session,
        [int]$TimeoutMs = 5000
    )
    if ($null -eq $Session.PendingRead) {
        $Session.PendingRead = $Session.Proc.StandardOutput.ReadLineAsync()
    }
    if ($Session.PendingRead.Wait($TimeoutMs)) {
        $line = $Session.PendingRead.Result
        $Session.PendingRead = $null
        if ($null -ne $line) {
            $null = $Session.RawLines.Add($line)
        }
        return [PSCustomObject]@{
            TimedOut = $false
            Eof      = ($null -eq $line)
            Line     = $line
        }
    }
    return [PSCustomObject]@{
        TimedOut = $true
        Eof      = $false
        Line     = $null
    }
}

function Invoke-McpRpc {
    param(
        [Parameter(Mandatory = $true)]$Session,
        [Parameter(Mandatory = $true)][string]$Method,
        [AllowNull()][object]$Params = $null,
        [int]$TimeoutMs = 10000
    )
    $id = $Session.NextId
    $Session.NextId++

    $payload = [ordered]@{
        jsonrpc = "2.0"
        id      = $id
        method  = $Method
    }
    if ($null -ne $Params) {
        $payload["params"] = $Params
    }
    $jsonLine = $payload | ConvertTo-Json -Depth 10 -Compress
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    Send-McpRawLine -Session $Session -Line $jsonLine

    $deadline = (Get-Date).AddMilliseconds($TimeoutMs)
    while ((Get-Date) -lt $deadline) {
        $remMs = [int][Math]::Max(50, ($deadline - (Get-Date)).TotalMilliseconds)
        $rd = Read-McpLine -Session $Session -TimeoutMs $remMs
        if ($rd.TimedOut) { break }
        if ($rd.Eof) { break }
        if ([string]::IsNullOrWhiteSpace($rd.Line)) { continue }

        $parsed = $null
        try {
            $parsed = $rd.Line | ConvertFrom-Json
        } catch {
            $null = $Session.NonJsonLines.Add($rd.Line)
            continue
        }

        if ((Has-Prop $parsed "id") -and ($null -ne $parsed.id) -and ([string]$parsed.id -eq [string]$id)) {
            $sw.Stop()
            return [PSCustomObject]@{
                Id        = $id
                TimedOut  = $false
                ElapsedMs = [Math]::Round($sw.Elapsed.TotalMilliseconds, 2)
                Raw       = $rd.Line
                Json      = $parsed
            }
        }
    }

    $sw.Stop()
    return [PSCustomObject]@{
        Id        = $id
        TimedOut  = $true
        ElapsedMs = [Math]::Round($sw.Elapsed.TotalMilliseconds, 2)
        Raw       = $null
        Json      = $null
    }
}

function Invoke-McpTool {
    param(
        [Parameter(Mandatory = $true)]$Session,
        [Parameter(Mandatory = $true)][string]$ToolName,
        [Parameter(Mandatory = $true)][hashtable]$Arguments,
        [int]$TimeoutMs = 15000
    )
    $rpc = Invoke-McpRpc -Session $Session -Method "tools/call" -Params @{
        name      = $ToolName
        arguments = $Arguments
    } -TimeoutMs $TimeoutMs

    $isError = $true
    $contentText = ""
    $structured = $null
    $rpcError = $null

    if ($null -ne $rpc.Json) {
        if (Has-Prop $rpc.Json "error") {
            $rpcError = $rpc.Json.error
        } elseif (Has-Prop $rpc.Json "result") {
            $res = $rpc.Json.result
            $isError = if (Has-Prop $res "isError") { [bool]$res.isError } else { $false }
            if ((Has-Prop $res "structuredContent") -and $null -ne $res.structuredContent) {
                $structured = $res.structuredContent
            }
            if ((Has-Prop $res "content") -and $null -ne $res.content) {
                $parts = @()
                foreach ($c in @($res.content)) {
                    if ((Has-Prop $c "text") -and $null -ne $c.text) {
                        $parts += [string]$c.text
                    }
                }
                $contentText = ($parts -join "`n")
            }
            if ($null -eq $structured -and -not [string]::IsNullOrWhiteSpace($contentText)) {
                try {
                    $structured = $contentText | ConvertFrom-Json
                } catch {}
            }
        }
    }

    return [PSCustomObject]@{
        ToolName    = $ToolName
        TimedOut    = $rpc.TimedOut
        ElapsedMs   = $rpc.ElapsedMs
        RpcError    = $rpcError
        IsError     = $isError
        Text        = $contentText
        Structured  = $structured
        Raw         = $rpc.Raw
        Json        = $rpc.Json
    }
}

function Stop-McpSession {
    param([Parameter(Mandatory = $true)]$Session)
    try {
        if (-not $Session.Proc.HasExited) {
            $Session.Proc.StandardInput.Close()
        }
    } catch {}
    $exited = $false
    try { $exited = $Session.Proc.WaitForExit(5000) } catch {}
    if (-not $exited) {
        try {
            $Session.Proc.Kill()
            $null = $Session.Proc.WaitForExit(2000)
        } catch {}
    }
    $exitCode = if ($exited) { $Session.Proc.ExitCode } else { -999 }
    $stderrText = ""
    try {
        if ($Session.StderrTask.Wait(2000)) {
            $stderrText = [string]$Session.StderrTask.Result
        }
    } catch {}
    try { $Session.Proc.Dispose() } catch {}
    return [PSCustomObject]@{
        ExitedCleanly = $exited
        ExitCode      = $exitCode
        Stderr        = $stderrText
        NonJsonCount  = $Session.NonJsonLines.Count
        NonJsonLines  = @($Session.NonJsonLines)
    }
}

function Pick-SchemaKey {
    param(
        $ToolSchema,
        [string[]]$Candidates,
        [string]$Fallback
    )
    if ($null -ne $ToolSchema -and (Has-Prop $ToolSchema "inputSchema")) {
        $inSchema = $ToolSchema.inputSchema
        if ($null -ne $inSchema -and (Has-Prop $inSchema "properties") -and $null -ne $inSchema.properties) {
            foreach ($cand in $Candidates) {
                if (Has-Prop $inSchema.properties $cand) {
                    return $cand
                }
            }
        }
    }
    return $Fallback
}

function Extract-ContradictionFlag {
    param($ToolResult)
    if ($null -ne $ToolResult.Structured) {
        foreach ($k in @("contradiction_detected", "has_conflict", "conflict_detected", "contradiction")) {
            if (Has-Prop $ToolResult.Structured $k) {
                return [bool](Get-PropVal $ToolResult.Structured $k $false)
            }
        }
        if (Has-Prop $ToolResult.Structured "contradictions") {
            return ((Count-Safe $ToolResult.Structured.contradictions) -gt 0)
        }
        if (Has-Prop $ToolResult.Structured "conflicts") {
            return ((Count-Safe $ToolResult.Structured.conflicts) -gt 0)
        }
    }
    if (-not [string]::IsNullOrWhiteSpace($ToolResult.Text)) {
        if ($ToolResult.Text -match '"contradiction_detected"\s*:\s*true') { return $true }
    }
    return $false
}

function Extract-ContradictionCount {
    param($Obj, [string]$RawText = "")
    if ($null -ne $Obj) {
        if ($Obj -is [System.Array]) { return $Obj.Count }
        foreach ($k in @("contradictions", "conflicts", "items", "unresolved_conflicts")) {
            if (Has-Prop $Obj $k) {
                return (Count-Safe (Get-PropVal $Obj $k $null))
            }
        }
        foreach ($k in @("count", "total", "contradiction_count")) {
            if (Has-Prop $Obj $k) {
                return [int](Get-PropVal $Obj $k 0)
            }
        }
    }
    return 0
}

function Extract-RecallMatchesAndConflicts {
    param($Obj, [string]$RawText = "")
    $hitCount = 0
    $conflictCount = 0
    $reportedLatency = -1.0

    if ($null -ne $Obj) {
        foreach ($k in @("facts", "matches", "memories", "results", "hits", "proof_chain", "relations")) {
            if (Has-Prop $Obj $k) {
                $c = Count-Safe (Get-PropVal $Obj $k $null)
                if ($c -gt $hitCount) { $hitCount = $c }
            }
        }
        foreach ($k in @("contradictions", "conflicts", "unresolved_conflicts")) {
            if (Has-Prop $Obj $k) {
                $cc = Count-Safe (Get-PropVal $Obj $k $null)
                if ($cc -gt $conflictCount) { $conflictCount = $cc }
            }
        }
        if (Has-Prop $Obj "hits") {
            foreach ($h in @(Get-PropVal $Obj "hits" @())) {
                if ($null -ne $h -and (Has-Prop $h "conflicts")) {
                    $conflictCount += (Count-Safe (Get-PropVal $h "conflicts" $null))
                }
            }
        }
        if (Has-Prop $Obj "direct_answer") {
            $da = Get-PropVal $Obj "direct_answer" $null
            if ($null -ne $da -and (Has-Prop $da "unresolved_conflicts")) {
                $daC = Count-Safe (Get-PropVal $da "unresolved_conflicts" $null)
                if ($daC -gt $conflictCount) { $conflictCount = $daC }
            }
        }
        foreach ($k in @("latency_ms", "elapsed_ms", "query_ms")) {
            if (Has-Prop $Obj $k) {
                $reportedLatency = [double](Get-PropVal $Obj $k -1.0)
            }
        }
    }

    return [PSCustomObject]@{
        HitCount        = $hitCount
        ConflictCount   = $conflictCount
        ReportedLatency = $reportedLatency
        RawText         = $RawText
    }
}

# ==============================================================================
# Main Verification Flow
# ==============================================================================
Write-Host "KORTA-MUQA v1.0 Swiss-Watch MCP + WAL + REST + Benchmark Audit" -ForegroundColor White
Write-Host "  Server Binary : $ServerBinary"
Write-Host "  MCP Binary    : $McpBinary"
Write-Host "  Isolated Port : $Port (User port 7777 untouched)"
Write-Host "  Isolated DB   : $DbPath"
Write-Host "  Report JSON   : $ReportJsonPath"

$hasServerBin = Test-Path -LiteralPath $ServerBinary
$hasMcpBin = Test-Path -LiteralPath $McpBinary
Record-Check -Name "Compiled muqa-server.exe exists" -Passed $hasServerBin -Detail $ServerBinary
Record-Check -Name "Compiled muqa-mcp.exe exists" -Passed $hasMcpBin -Detail $McpBinary
if (-not ($hasServerBin -and $hasMcpBin)) {
    Write-Host "Aborting: missing compiled binaries." -ForegroundColor Red
    exit 1
}

Remove-TempDbFiles -BaseDbPath $DbPath
foreach ($logFile in @($ServerStdoutLog, $ServerStderrLog)) {
    if (Test-Path -LiteralPath $logFile) { Remove-Item -LiteralPath $logFile -Force -ErrorAction SilentlyContinue }
}

$mcpSession1 = $null
$mcpSession2 = $null
$serverProc = $null
$toolSchemas = @{}

try {
    # ==========================================================================
    # PART 1: Real Live muqa-mcp.exe JSON-RPC 2.0 over Stdio E2E
    # ==========================================================================
    Write-Section "1. Live muqa-mcp.exe JSON-RPC 2.0 Stdio Protocol & All 7 Tools"
    $mcpSession1 = Start-McpSession -BinaryPath $McpBinary -TargetDbPath $DbPath

    # 1a. Verify zero startup stdout pollution before initialize
    $startupProbe = Read-McpLine -Session $mcpSession1 -TimeoutMs 250
    $noStartupNoise = $startupProbe.TimedOut
    if (-not $noStartupNoise -and -not [string]::IsNullOrWhiteSpace($startupProbe.Line)) {
        $null = $mcpSession1.NonJsonLines.Add($startupProbe.Line)
    }
    Record-Check -Name "muqa-mcp emits zero startup noise on stdout" -Passed $noStartupNoise -Detail ("timed_out_clean=$noStartupNoise, line=$($startupProbe.Line)")

    # 1b. initialize handshake
    $initRpc = Invoke-McpRpc -Session $mcpSession1 -Method "initialize" -Params @{
        protocolVersion = "2024-11-05"
        capabilities    = @{}
        clientInfo      = @{ name = "swiss-watch-qa"; version = "1.0.0" }
    } -TimeoutMs 8000

    $initRes = if ($null -ne $initRpc.Json -and (Has-Prop $initRpc.Json "result")) { $initRpc.Json.result } else { $null }
    $protoVer = [string](Get-PropVal $initRes "protocolVersion" "")
    $srvInfo = Get-PropVal $initRes "serverInfo" $null
    $srvName = [string](Get-PropVal $srvInfo "name" "")
    $caps = Get-PropVal $initRes "capabilities" $null
    $hasToolsCap = ($null -ne $caps -and (Has-Prop $caps "tools"))
    Record-Check -Name "MCP initialize returns protocolVersion & serverInfo.name=='korta-muqa'" -Passed (
        (-not $initRpc.TimedOut) -and
        (-not [string]::IsNullOrWhiteSpace($protoVer)) -and
        ($srvName -eq "korta-muqa") -and
        $hasToolsCap
    ) -Detail ("proto='$protoVer', server='$srvName', toolsCap=$hasToolsCap, ms=$($initRpc.ElapsedMs)")
    $script:AuditDetails["mcp_initialize"] = $initRpc.Json

    # 1c. notifications/initialized -> MUST NOT emit any response!
    $notifJson = (@{ jsonrpc = "2.0"; method = "notifications/initialized" } | ConvertTo-Json -Compress)
    Send-McpRawLine -Session $mcpSession1 -Line $notifJson
    $notifProbe = Read-McpLine -Session $mcpSession1 -TimeoutMs 400
    Record-Check -Name "MCP notifications/initialized emits zero spurious response" -Passed $notifProbe.TimedOut -Detail ("timed_out_silent=$($notifProbe.TimedOut), unexpected=$($notifProbe.Line)")

    # 1d. tools/list -> assert all 7 tools with valid schemas
    $listRpc = Invoke-McpRpc -Session $mcpSession1 -Method "tools/list" -Params @{} -TimeoutMs 8000
    $toolsArr = @()
    if ($null -ne $listRpc.Json -and (Has-Prop $listRpc.Json "result") -and (Has-Prop $listRpc.Json.result "tools")) {
        $toolsArr = @($listRpc.Json.result.tools)
    }
    foreach ($t in $toolsArr) {
        if (Has-Prop $t "name") {
            $toolSchemas[[string]$t.name] = $t
        }
    }
    $expectedTools = @(
        "muqa_remember",
        "muqa_recall",
        "muqa_check_truth",
        "muqa_contradictions",
        "muqa_dream",
        "muqa_digest",
        "muqa_forget"
    )
    $missingTools = @()
    $badSchemas = @()
    foreach ($tn in $expectedTools) {
        if (-not $toolSchemas.ContainsKey($tn)) {
            $missingTools += $tn
        } else {
            $ts = $toolSchemas[$tn]
            $desc = [string](Get-PropVal $ts "description" "")
            $schemaObj = Get-PropVal $ts "inputSchema" $null
            $schemaType = [string](Get-PropVal $schemaObj "type" "")
            if ([string]::IsNullOrWhiteSpace($desc) -or $schemaType -ne "object") {
                $badSchemas += "$tn(desc_len=$($desc.Length),type='$schemaType')"
            }
        }
    }
    Record-Check -Name "MCP tools/list exposes all 7 tools with valid object schemas" -Passed (
        $missingTools.Count -eq 0 -and $badSchemas.Count -eq 0 -and $toolsArr.Count -ge 7
    ) -Detail ("total=$($toolsArr.Count), missing=[$($missingTools -join ',')], bad_schemas=[$($badSchemas -join ',')]")
    $script:AuditDetails["mcp_tools"] = @($toolsArr | ForEach-Object { $_.name })

    # Determine advertised parameter names from tool schemas
    $remTextKey = Pick-SchemaKey $toolSchemas["muqa_remember"] @("text", "fact", "statement", "content") "text"
    $remScopeKey = Pick-SchemaKey $toolSchemas["muqa_remember"] @("scope", "namespace", "project") "scope"
    $recQueryKey = Pick-SchemaKey $toolSchemas["muqa_recall"] @("query", "question", "text") "query"
    $recScopeKey = Pick-SchemaKey $toolSchemas["muqa_recall"] @("scope", "namespace", "project") "scope"
    $chkClaimKey = Pick-SchemaKey $toolSchemas["muqa_check_truth"] @("claim", "statement", "text", "query") "claim"
    $cntScopeKey = Pick-SchemaKey $toolSchemas["muqa_contradictions"] @("scope", "namespace") "scope"
    $fgtConceptKey = Pick-SchemaKey $toolSchemas["muqa_forget"] @("concept", "name", "topic", "subject") "concept"

    # 1e. muqa_remember (positive fact)
    $rem1Args = @{ $remTextKey = $TxtRemPos; $remScopeKey = "project:smartstock" }
    $rem1 = Invoke-McpTool -Session $mcpSession1 -ToolName "muqa_remember" -Arguments $rem1Args
    $rem1Contra = Extract-ContradictionFlag $rem1
    Record-Check -Name "MCP muqa_remember (positive) stores cleanly with contradiction_detected==false" -Passed (
        (-not $rem1.TimedOut) -and ($null -eq $rem1.RpcError) -and (-not $rem1.IsError) -and (-not $rem1Contra)
    ) -Detail ("isError=$($rem1.IsError), contra=$rem1Contra, ms=$($rem1.ElapsedMs)")
    $script:AuditDetails["mcp_remember_pos"] = if ($null -ne $rem1.Structured) { $rem1.Structured } else { $rem1.Text }

    # 1f. muqa_remember (contradicting fact in same scope!)
    $rem2Args = @{ $remTextKey = $TxtRemNeg; $remScopeKey = "project:smartstock" }
    $rem2 = Invoke-McpTool -Session $mcpSession1 -ToolName "muqa_remember" -Arguments $rem2Args
    $rem2Contra = Extract-ContradictionFlag $rem2
    Record-Check -Name "MCP muqa_remember (negation) detects contradiction_detected==true" -Passed (
        (-not $rem2.TimedOut) -and ($null -eq $rem2.RpcError) -and (-not $rem2.IsError) -and $rem2Contra
    ) -Detail ("isError=$($rem2.IsError), contra=$rem2Contra, ms=$($rem2.ElapsedMs)")
    $script:AuditDetails["mcp_remember_neg"] = if ($null -ne $rem2.Structured) { $rem2.Structured } else { $rem2.Text }

    # 1g. muqa_contradictions
    $cntArgs = @{}
    $cntTool = if ($toolSchemas.ContainsKey("muqa_contradictions")) { $toolSchemas["muqa_contradictions"] } else { $null }
    $cntInSchema = Get-PropVal $cntTool "inputSchema" $null
    $cntProps = Get-PropVal $cntInSchema "properties" $null
    if ($null -ne $cntProps -and (Has-Prop $cntProps $cntScopeKey)) {
        $cntArgs[$cntScopeKey] = "project:smartstock"
    }
    $cntRes = Invoke-McpTool -Session $mcpSession1 -ToolName "muqa_contradictions" -Arguments $cntArgs
    $cntCount = Extract-ContradictionCount -Obj $cntRes.Structured -RawText $cntRes.Text
    $cntMentions = ($cntRes.Text -match "SmartStock|PostgreSQL")
    Record-Check -Name "MCP muqa_contradictions lists >= 1 active contradiction" -Passed (
        (-not $cntRes.TimedOut) -and ($null -eq $cntRes.RpcError) -and (-not $cntRes.IsError) -and ($cntCount -ge 1 -or $cntMentions)
    ) -Detail ("count=$cntCount, mentions_smartstock=$cntMentions, ms=$($cntRes.ElapsedMs)")
    $script:AuditDetails["mcp_contradictions"] = if ($null -ne $cntRes.Structured) { $cntRes.Structured } else { $cntRes.Text }

    # 1h. muqa_recall -> hit found, latency_ms < 25, conflicts surfaced
    $recArgs = @{ $recQueryKey = $TxtRecSmart; $recScopeKey = "project:smartstock" }
    $recRes = Invoke-McpTool -Session $mcpSession1 -ToolName "muqa_recall" -Arguments $recArgs
    $recInfo = Extract-RecallMatchesAndConflicts -Obj $recRes.Structured -RawText $recRes.Text
    $recHasHit = ($recInfo.HitCount -ge 1) -or ($recRes.Text -match "PostgreSQL")
    $recHasConflict = ($recInfo.ConflictCount -ge 1) -or ($recRes.Text -match "ContestedConflict")
    $effectiveLatency = if ($recInfo.ReportedLatency -ge 0) { $recInfo.ReportedLatency } else { $recRes.ElapsedMs }
    Record-Check -Name "MCP muqa_recall finds SmartStock hit & surfaces conflict (< 25ms)" -Passed (
        (-not $recRes.TimedOut) -and ($null -eq $recRes.RpcError) -and (-not $recRes.IsError) -and
        $recHasHit -and $recHasConflict -and ($effectiveLatency -lt 25.0)
    ) -Detail ("hits=$($recInfo.HitCount), conflicts=$($recInfo.ConflictCount), reported_ms=$($recInfo.ReportedLatency), rtt_ms=$($recRes.ElapsedMs)")
    $script:AuditDetails["mcp_recall"] = if ($null -ne $recRes.Structured) { $recRes.Structured } else { $recRes.Text }

    # 1i. muqa_check_truth
    $chkArgs = @{ $chkClaimKey = $TxtRemPos }
    $chkRes = Invoke-McpTool -Session $mcpSession1 -ToolName "muqa_check_truth" -Arguments $chkArgs
    Record-Check -Name "MCP muqa_check_truth succeeds cleanly on contested claim" -Passed (
        (-not $chkRes.TimedOut) -and ($null -eq $chkRes.RpcError) -and (-not $chkRes.IsError) -and ($chkRes.Text.Length -gt 10)
    ) -Detail ("isError=$($chkRes.IsError), len=$($chkRes.Text.Length), ms=$($chkRes.ElapsedMs)")
    $script:AuditDetails["mcp_check_truth"] = if ($null -ne $chkRes.Structured) { $chkRes.Structured } else { $chkRes.Text }

    # 1j. muqa_dream
    $drmRes = Invoke-McpTool -Session $mcpSession1 -ToolName "muqa_dream" -Arguments @{}
    Record-Check -Name "MCP muqa_dream consolidates cleanly" -Passed (
        (-not $drmRes.TimedOut) -and ($null -eq $drmRes.RpcError) -and (-not $drmRes.IsError) -and ($drmRes.Text.Length -gt 5)
    ) -Detail ("isError=$($drmRes.IsError), ms=$($drmRes.ElapsedMs)")

    # 1k. muqa_digest
    $digRes = Invoke-McpTool -Session $mcpSession1 -ToolName "muqa_digest" -Arguments @{}
    Record-Check -Name "MCP muqa_digest returns plain-Russian digest" -Passed (
        (-not $digRes.TimedOut) -and ($null -eq $digRes.RpcError) -and (-not $digRes.IsError) -and ($digRes.Text.Length -gt 20)
    ) -Detail ("isError=$($digRes.IsError), len=$($digRes.Text.Length), ms=$($digRes.ElapsedMs)")

    # 1l. muqa_forget
    $fgtArgs = @{ $fgtConceptKey = "SmartStock" }
    $fgtRes = Invoke-McpTool -Session $mcpSession1 -ToolName "muqa_forget" -Arguments $fgtArgs
    $cntAfterForget = Invoke-McpTool -Session $mcpSession1 -ToolName "muqa_contradictions" -Arguments $cntArgs
    $cntAfterCount = Extract-ContradictionCount -Obj $cntAfterForget.Structured -RawText $cntAfterForget.Text
    Record-Check -Name "MCP muqa_forget removes SmartStock & clears its contradictions" -Passed (
        (-not $fgtRes.TimedOut) -and ($null -eq $fgtRes.RpcError) -and (-not $fgtRes.IsError) -and ($cntAfterCount -eq 0)
    ) -Detail ("isError=$($fgtRes.IsError), contradictions_after=$cntAfterCount, ms=$($fgtRes.ElapsedMs)")

    # 1m. Adversarial JSON-RPC tests: malformed JSON (-32700) & unknown method (-32601)
    Send-McpRawLine -Session $mcpSession1 -Line "{not valid json!!!"
    $badJsonRd = Read-McpLine -Session $mcpSession1 -TimeoutMs 5000
    $badJsonParsed = $null
    if (-not $badJsonRd.TimedOut -and -not $badJsonRd.Eof -and -not [string]::IsNullOrWhiteSpace($badJsonRd.Line)) {
        try { $badJsonParsed = $badJsonRd.Line | ConvertFrom-Json } catch {}
    }
    $parseErrCode = if ($null -ne $badJsonParsed -and (Has-Prop $badJsonParsed "error")) { [int](Get-PropVal $badJsonParsed.error "code" 0) } else { 0 }
    Record-Check -Name "MCP malformed JSON returns JSON-RPC -32700 without crashing" -Passed ($parseErrCode -eq -32700) -Detail ("code=$parseErrCode, raw=$($badJsonRd.Line)")

    $unkRpc = Invoke-McpRpc -Session $mcpSession1 -Method "muqa/unknown_method_xyz" -Params @{} -TimeoutMs 5000
    $unkErrCode = if ($null -ne $unkRpc.Json -and (Has-Prop $unkRpc.Json "error")) { [int](Get-PropVal $unkRpc.Json.error "code" 0) } else { 0 }
    Record-Check -Name "MCP unknown method returns JSON-RPC -32601 without crashing" -Passed ($unkErrCode -eq -32601) -Detail ("code=$unkErrCode, raw=$($unkRpc.Raw)")

    $unkTool = Invoke-McpTool -Session $mcpSession1 -ToolName "muqa_nonexistent_tool" -Arguments @{}
    $unkToolHandled = (-not $unkTool.TimedOut) -and ($null -ne $unkTool.RpcError -or $unkTool.IsError)
    Record-Check -Name "MCP unknown tool name handled gracefully (error, no crash)" -Passed $unkToolHandled -Detail ("rpcErr=$($null -ne $unkTool.RpcError), isError=$($unkTool.IsError)")

    # Verify still alive via ping or tools/list after adversarial inputs
    $aliveList = Invoke-McpRpc -Session $mcpSession1 -Method "tools/list" -Params @{} -TimeoutMs 5000
    Record-Check -Name "muqa-mcp stays alive after adversarial JSON-RPC inputs" -Passed ((-not $aliveList.TimedOut) -and ($null -ne $aliveList.Json) -and (Has-Prop $aliveList.Json "result"))

    # Close session 1 cleanly and inspect stdout purity + stderr panics + ExitCode
    $stop1 = Stop-McpSession -Session $mcpSession1
    $mcpSession1 = $null
    $mcp1HasPanic = ($stop1.Stderr -match "panicked at|thread '.*' panicked")
    Record-Check -Name "muqa-mcp had ZERO non-JSON stdout pollution" -Passed ($stop1.NonJsonCount -eq 0) -Detail ("non_json_lines=$($stop1.NonJsonCount)")
    Record-Check -Name "muqa-mcp exits cleanly on stdin EOF (ExitCode==0, 0 panics)" -Passed ($stop1.ExitedCleanly -and $stop1.ExitCode -eq 0 -and (-not $mcp1HasPanic)) -Detail ("exited=$($stop1.ExitedCleanly), code=$($stop1.ExitCode), stderr_len=$($stop1.Stderr.Length)")

    # ==========================================================================
    # PART 2: Concurrent Shared-SQLite-WAL (muqa-mcp.exe + muqa-server.exe!)
    # ==========================================================================
    Write-Section "2. Concurrent Shared-SQLite-WAL (muqa-mcp.exe + muqa-server.exe on SAME DB)"

    $prevPort = $env:MUQA_PORT
    $prevDb = $env:MUQA_DB_PATH
    $env:MUQA_PORT = "$Port"
    $env:MUQA_DB_PATH = $DbPath
    try {
        $serverProc = Start-Process -FilePath $ServerBinary `
            -WorkingDirectory $RepoRoot `
            -RedirectStandardOutput $ServerStdoutLog `
            -RedirectStandardError $ServerStderrLog `
            -NoNewWindow `
            -PassThru
        $null = $serverProc.Handle
    } finally {
        if ($null -eq $prevPort) { Remove-Item Env:\MUQA_PORT -ErrorAction SilentlyContinue } else { $env:MUQA_PORT = $prevPort }
        if ($null -eq $prevDb) { Remove-Item Env:\MUQA_DB_PATH -ErrorAction SilentlyContinue } else { $env:MUQA_DB_PATH = $prevDb }
    }

    $healthy = $false
    for ($i = 0; $i -lt 50; $i++) {
        if ($serverProc.HasExited) { break }
        $h = Invoke-MuqaHttp -Method "GET" -Path "/api/health" -TimeoutMs 2000
        if ($h.StatusCode -eq 200 -and $null -ne $h.Json -and (Get-PropVal $h.Json "ok" $false) -eq $true) {
            $healthy = $true
            $script:AuditDetails["server_health"] = $h.Json
            break
        }
        Start-Sleep -Milliseconds 200
    }
    Record-Check -Name "muqa-server starts on isolated port $Port with shared temp DB" -Passed $healthy -Detail ("PID=$($serverProc.Id)")
    if (-not $healthy) { throw "muqa-server failed health check on port $Port" }

    # Verify UI contains the new Connect-to-AI panel ("Podklyuchit k II")
    $uiRes = Invoke-MuqaHttp -Method "GET" -Path "/" -TimeoutMs 8000
    $uiHasConnect = ($uiRes.StatusCode -eq 200) -and ($uiRes.BodyText.IndexOf($TxtUiConnectTab) -ge 0)
    Record-Check -Name "Embedded UI includes new v1.0 AI Connection view" -Passed $uiHasConnect -Detail ("HTTP=$($uiRes.StatusCode), bytes=$($uiRes.BodyText.Length)")

    $stateBeforeWal = Invoke-MuqaHttp -Method "GET" -Path "/api/state" -TimeoutMs 5000
    $conceptsBeforeWal = if ($null -ne $stateBeforeWal.Json -and (Has-Prop $stateBeforeWal.Json "snapshot")) { [int]$stateBeforeWal.Json.snapshot.stats.concept_count } else { -1 }

    # Spawn muqa-mcp.exe simultaneously against the EXACT SAME SQLite DB!
    $mcpSession2 = Start-McpSession -BinaryPath $McpBinary -TargetDbPath $DbPath
    $init2 = Invoke-McpRpc -Session $mcpSession2 -Method "initialize" -Params @{
        protocolVersion = "2024-11-05"
        capabilities    = @{}
        clientInfo      = @{ name = "swiss-watch-wal-test"; version = "1.0.0" }
    } -TimeoutMs 8000
    Send-McpRawLine -Session $mcpSession2 -Line (@{ jsonrpc = "2.0"; method = "notifications/initialized" } | ConvertTo-Json -Compress)

    # Interleaved concurrent writes from muqa-mcp + live reads from muqa-server
    $walDbLockErrors = 0
    $walWriteOk = 0
    $walReadOk = 0

    $w0 = Invoke-McpTool -Session $mcpSession2 -ToolName "muqa_remember" -Arguments @{
        $remTextKey  = $TxtWalFact
        $remScopeKey = "project:waltest"
    }
    if ((-not $w0.TimedOut) -and ($null -eq $w0.RpcError) -and (-not $w0.IsError)) { $walWriteOk++ }
    if (Test-HasDbLocked ($w0.Raw + " " + $w0.Text)) { $walDbLockErrors++ }

    for ($k = 1; $k -le 8; $k++) {
        $factLine = "ServiceModule$k uses EngineLayer$k"
        $wk = Invoke-McpTool -Session $mcpSession2 -ToolName "muqa_remember" -Arguments @{
            $remTextKey  = $factLine
            $remScopeKey = "project:waltest"
        }
        if ((-not $wk.TimedOut) -and ($null -eq $wk.RpcError) -and (-not $wk.IsError)) { $walWriteOk++ }
        if (Test-HasDbLocked ($wk.Raw + " " + $wk.Text)) { $walDbLockErrors++ }

        $stLive = Invoke-MuqaHttp -Method "GET" -Path "/api/state" -TimeoutMs 5000
        if ($stLive.StatusCode -eq 200) { $walReadOk++ }
        if (Test-HasDbLocked $stLive.BodyText) { $walDbLockErrors++ }

        $recLive = Invoke-MuqaHttp -Method "POST" -Path "/api/v1/recall" -Body @{ query = $TxtWalQuery; scope = "project:waltest" } -TimeoutMs 5000
        if ($recLive.StatusCode -eq 200) { $walReadOk++ }
        if (Test-HasDbLocked $recLive.BodyText) { $walDbLockErrors++ }
    }

    Record-Check -Name "Concurrent WAL writes (muqa-mcp) + reads (muqa-server): ZERO database-is-locked errors" -Passed (
        $walDbLockErrors -eq 0 -and $walWriteOk -eq 9 -and $walReadOk -eq 16
    ) -Detail ("mcp_writes=$walWriteOk/9, rest_reads=$walReadOk/16, db_lock_errors=$walDbLockErrors")

    # Wait up to 3s for muqa-server WAL cache sync & verify cross-process live visibility
    $walVisibleInRecall = $false
    $walVisibleInState = $false
    $conceptsAfterWal = $conceptsBeforeWal
    $walRecallRes = $null
    for ($try = 0; $try -lt 10; $try++) {
        $walRecallRes = Invoke-MuqaHttp -Method "POST" -Path "/api/v1/recall" -Body @{ query = $TxtWalQuery; scope = "project:waltest" } -TimeoutMs 5000
        if ($walRecallRes.StatusCode -eq 200 -and ($walRecallRes.BodyText -match "SQLite|WAL|KortaMuqa")) {
            $walVisibleInRecall = $true
        }
        $stAfter = Invoke-MuqaHttp -Method "GET" -Path "/api/state" -TimeoutMs 5000
        if ($stAfter.StatusCode -eq 200 -and $null -ne $stAfter.Json -and (Has-Prop $stAfter.Json "snapshot")) {
            $conceptsAfterWal = [int]$stAfter.Json.snapshot.stats.concept_count
            if ($conceptsAfterWal -gt $conceptsBeforeWal) {
                $walVisibleInState = $true
            }
        }
        if ($walVisibleInRecall -and $walVisibleInState) { break }
        Start-Sleep -Milliseconds 300
    }
    Record-Check -Name "Memory written by muqa-mcp appears LIVE in muqa-server /api/v1/recall" -Passed $walVisibleInRecall -Detail ("HTTP=$($walRecallRes.StatusCode), ms=$($walRecallRes.ElapsedMs)")
    Record-Check -Name "Memory written by muqa-mcp syncs LIVE into muqa-server /api/state" -Passed $walVisibleInState -Detail ("concepts: $conceptsBeforeWal -> $conceptsAfterWal")
    $script:AuditDetails["wal_recall_from_server"] = $walRecallRes.Json

    $stop2 = Stop-McpSession -Session $mcpSession2
    $mcpSession2 = $null
    $mcp2LockErr = Test-HasDbLocked $stop2.Stderr
    Record-Check -Name "Second concurrent muqa-mcp exits cleanly (ExitCode==0, 0 lock errors in stderr)" -Passed ($stop2.ExitedCleanly -and $stop2.ExitCode -eq 0 -and (-not $mcp2LockErr)) -Detail ("code=$($stop2.ExitCode), stderr_len=$($stop2.Stderr.Length)")

    # ==========================================================================
    # PART 3: REST API v1 + Live Recall Benchmark (p50 / p95)
    # ==========================================================================
    Write-Section "3. REST API v1 (/api/v1/remember, recall, contradictions, forget) & Benchmark"

    $rPos = Invoke-MuqaHttp -Method "POST" -Path "/api/v1/remember" -Body @{ text = $TxtRestPos; scope = "project:bench" }
    $rPosContra = if ($null -ne $rPos.Json) { [bool](Get-PropVal $rPos.Json "contradiction_detected" $false) } else { $false }
    Record-Check -Name "POST /api/v1/remember (positive) returns HTTP 200, contradiction==false" -Passed ($rPos.StatusCode -eq 200 -and (-not $rPosContra)) -Detail ("HTTP=$($rPos.StatusCode), contra=$rPosContra, ms=$($rPos.ElapsedMs)")

    $rNeg = Invoke-MuqaHttp -Method "POST" -Path "/api/v1/remember" -Body @{ text = $TxtRestNeg; scope = "project:bench" }
    $rNegContra = if ($null -ne $rNeg.Json) { [bool](Get-PropVal $rNeg.Json "contradiction_detected" $false) } else { $false }
    Record-Check -Name "POST /api/v1/remember (negation) returns HTTP 200, contradiction==true" -Passed ($rNeg.StatusCode -eq 200 -and $rNegContra) -Detail ("HTTP=$($rNeg.StatusCode), contra=$rNegContra, ms=$($rNeg.ElapsedMs)")
    $script:AuditDetails["rest_remember_neg"] = $rNeg.Json

    $rContra = Invoke-MuqaHttp -Method "GET" -Path "/api/v1/contradictions?scope=project:bench"
    $rContraCount = Extract-ContradictionCount -Obj $rContra.Json -RawText $rContra.BodyText
    Record-Check -Name "GET /api/v1/contradictions lists >= 1 Redis contradiction" -Passed ($rContra.StatusCode -eq 200 -and $rContraCount -ge 1) -Detail ("HTTP=$($rContra.StatusCode), count=$rContraCount, ms=$($rContra.ElapsedMs)")
    $script:AuditDetails["rest_contradictions"] = $rContra.Json

    $rRec = Invoke-MuqaHttp -Method "POST" -Path "/api/v1/recall" -Body @{ query = $TxtRestQuery; scope = "project:bench" }
    $rRecInfo = Extract-RecallMatchesAndConflicts -Obj $rRec.Json -RawText $rRec.BodyText
    Record-Check -Name "POST /api/v1/recall returns Redis hit & surfaces conflict" -Passed (
        $rRec.StatusCode -eq 200 -and ($rRecInfo.HitCount -ge 1) -and ($rRecInfo.ConflictCount -ge 1)
    ) -Detail ("HTTP=$($rRec.StatusCode), hits=$($rRecInfo.HitCount), conflicts=$($rRecInfo.ConflictCount), ms=$($rRec.ElapsedMs)")
    $script:AuditDetails["rest_recall"] = $rRec.Json

    # Seed 25 extra benchmark memories across scopes before timing 50 recalls
    $seedOk = 0
    for ($s = 1; $s -le 25; $s++) {
        $sr = Invoke-MuqaHttp -Method "POST" -Path "/api/v1/remember" -Body @{
            text  = "BenchComponent$s uses BenchProtocol$s"
            scope = "project:bench"
        }
        if ($sr.StatusCode -eq 200) { $seedOk++ }
    }
    Record-Check -Name "Benchmark corpus seeded via POST /api/v1/remember (25/25)" -Passed ($seedOk -eq 25) -Detail ("seeded=$seedOk/25")

    # Warmup + 50 live recall queries measuring HTTP round-trip & server-reported latency
    $null = Invoke-MuqaHttp -Method "POST" -Path "/api/v1/recall" -Body @{ query = $TxtRestQuery; scope = "project:bench" }
    $httpLatencies = New-Object System.Collections.Generic.List[double]
    $srvLatencies = New-Object System.Collections.Generic.List[double]
    $benchPass = 0
    $benchQueries = @(
        @{ query = $TxtRestQuery; scope = "project:bench" },
        @{ query = $TxtWalQuery; scope = "project:waltest" },
        @{ query = "BenchComponent12"; scope = "project:bench" },
        @{ query = "BenchProtocol7"; scope = "project:bench" },
        @{ query = "Redis"; scope = "project:bench" }
    )
    for ($b = 0; $b -lt 50; $b++) {
        $q = $benchQueries[$b % $benchQueries.Count]
        $br = Invoke-MuqaHttp -Method "POST" -Path "/api/v1/recall" -Body $q -TimeoutMs 5000
        if ($br.StatusCode -eq 200) {
            $benchPass++
            $httpLatencies.Add([double]$br.ElapsedMs)
            $info = Extract-RecallMatchesAndConflicts -Obj $br.Json -RawText $br.BodyText
            if ($info.ReportedLatency -ge 0) {
                $srvLatencies.Add([double]$info.ReportedLatency)
            }
        }
    }
    $httpArr = $httpLatencies.ToArray()
    $p50Http = Get-Percentile -Values $httpArr -Pct 50
    $p95Http = Get-Percentile -Values $httpArr -Pct 95
    $minHttp = Get-Percentile -Values $httpArr -Pct 0
    $maxHttp = Get-Percentile -Values $httpArr -Pct 100

    $srvArr = $srvLatencies.ToArray()
    $p50Srv = if ($srvArr.Length -gt 0) { Get-Percentile -Values $srvArr -Pct 50 } else { $p50Http }
    $p95Srv = if ($srvArr.Length -gt 0) { Get-Percentile -Values $srvArr -Pct 95 } else { $p95Http }

    Record-Check -Name "Live Recall Benchmark (50 queries): 50/50 HTTP 200, p50 < 15ms, p95 < 25ms" -Passed (
        $benchPass -eq 50 -and $p50Http -lt 15.0 -and $p95Http -lt 25.0
    ) -Detail ("ok=$benchPass/50, http_ms=[min=$minHttp, p50=$p50Http, p95=$p95Http, max=$maxHttp], srv_ms=[p50=$p50Srv, p95=$p95Srv]")
    $script:AuditDetails["benchmark"] = [ordered]@{
        queries     = 50
        succeeded   = $benchPass
        http_min_ms = $minHttp
        http_p50_ms = $p50Http
        http_p95_ms = $p95Http
        http_max_ms = $maxHttp
        srv_p50_ms  = $p50Srv
        srv_p95_ms  = $p95Srv
    }

    # POST /api/v1/forget
    $rForget = Invoke-MuqaHttp -Method "POST" -Path "/api/v1/forget" -Body @{ concept = "Redis" }
    $rContraAfter = Invoke-MuqaHttp -Method "GET" -Path "/api/v1/contradictions?scope=project:bench"
    $rContraAfterCount = Extract-ContradictionCount -Obj $rContraAfter.Json -RawText $rContraAfter.BodyText
    Record-Check -Name "POST /api/v1/forget deletes Redis & clears its contradictions" -Passed ($rForget.StatusCode -eq 200 -and $rContraAfterCount -eq 0) -Detail ("HTTP=$($rForget.StatusCode), contradictions_after=$rContraAfterCount, ms=$($rForget.ElapsedMs)")

    # ==========================================================================
    # PART 4: Hardware Footprint (< 60 MB RAM, 0 MiB GPU VRAM) & Clean Shutdown
    # ==========================================================================
    Write-Section "4. Hardware Footprint (RAM < 60 MB, 0 MiB GPU VRAM) & Clean Shutdown"

    $liveProc = Get-Process -Id $serverProc.Id -ErrorAction SilentlyContinue
    $ramMb = if ($null -ne $liveProc) { [Math]::Round($liveProc.WorkingSet64 / 1MB, 2) } else { -1.0 }
    Record-Check -Name "muqa-server RAM WorkingSet < 60 MB" -Passed ($ramMb -gt 0 -and $ramMb -lt 60.0) -Detail ("WorkingSet64=${ramMb} MB")
    $script:AuditDetails["ram_mb"] = $ramMb

    $nvidiaSmi = Get-Command "nvidia-smi" -ErrorAction SilentlyContinue
    if ($null -eq $nvidiaSmi) {
        Record-Warn -Name "GPU 0 MiB VRAM check (nvidia-smi)" -Detail "nvidia-smi not found on PATH; skipped"
    } else {
        $gpuViolation = $false
        $gpuDetail = "0 MiB used by PID $($serverProc.Id) / muqa-server / muqa-mcp"
        $computeLines = @(& nvidia-smi --query-compute-apps=pid,process_name,used_gpu_memory --format=csv,noheader,nounits 2>&1)
        foreach ($line in $computeLines) {
            $text = [string]$line
            if ($text -match "\b$($serverProc.Id)\b" -or $text -match "muqa-server|muqa-mcp") {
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
            if ($text -match "\b$($serverProc.Id)\b" -or $text -match "muqa-server|muqa-mcp") {
                $gpuViolation = $true
                $gpuDetail = "Found in nvidia-smi process table: $($text.Trim())"
            }
        }
        Record-Check -Name "nvidia-smi confirms 0 MiB GPU VRAM used by muqa-server & muqa-mcp" -Passed (-not $gpuViolation) -Detail $gpuDetail
        $script:AuditDetails["gpu_vram_violation"] = $gpuViolation
    }

    $shutSw = [System.Diagnostics.Stopwatch]::StartNew()
    $shutRes = Invoke-MuqaHttp -Method "POST" -Path "/api/shutdown" -TimeoutMs 5000
    $srvExited = $serverProc.WaitForExit(10000)
    $shutSw.Stop()
    $shutMs = [Math]::Round($shutSw.Elapsed.TotalMilliseconds, 1)
    $srvExitCode = if ($srvExited) { $serverProc.ExitCode } else { -999 }
    Record-Check -Name "muqa-server shuts down cleanly on port $Port (ExitCode==0, < 5s)" -Passed ($srvExited -and $srvExitCode -eq 0 -and $shutMs -lt 5000.0) -Detail ("HTTP=$($shutRes.StatusCode), exited=$srvExited, code=$srvExitCode, ms=$shutMs")
    $script:AuditDetails["shutdown_ms"] = $shutMs
    $script:AuditDetails["shutdown_exit_code"] = $srvExitCode

    $srvStderr = if (Test-Path -LiteralPath $ServerStderrLog) { Get-Content -LiteralPath $ServerStderrLog -Raw -ErrorAction SilentlyContinue } else { "" }
    $srvHasPanic = (-not [string]::IsNullOrEmpty($srvStderr)) -and ($srvStderr -match "panicked at|thread '.*' panicked")
    $srvHasLock = Test-HasDbLocked $srvStderr
    $srvErrDetail = if ($srvHasPanic -or $srvHasLock) { "stderr had panic=$srvHasPanic lock=$srvHasLock" } else { "stderr clean" }
    Record-Check -Name "Zero Rust panics & zero SQLite lock errors in muqa-server stderr" -Passed ((-not $srvHasPanic) -and (-not $srvHasLock)) -Detail $srvErrDetail
}
catch {
    Record-Check -Name "Unhandled v1.0 Harness Exception" -Passed $false -Detail $_.Exception.Message
}
finally {
    if ($null -ne $mcpSession1) { try { $null = Stop-McpSession -Session $mcpSession1 } catch {} }
    if ($null -ne $mcpSession2) { try { $null = Stop-McpSession -Session $mcpSession2 } catch {} }
    if ($null -ne $serverProc -and -not $serverProc.HasExited) {
        try {
            Stop-Process -Id $serverProc.Id -Force -ErrorAction SilentlyContinue
            $null = $serverProc.WaitForExit(3000)
        } catch {}
    }

    if (-not $KeepDb) {
        Remove-TempDbFiles -BaseDbPath $DbPath
        $dbClean = -not (Test-Path -LiteralPath $DbPath)
        Record-Check -Name "Temporary isolated v1.0 DB cleaned up" -Passed $dbClean -Detail $DbPath
    }

    if ($script:FailCount -eq 0) {
        foreach ($logFile in @($ServerStdoutLog, $ServerStderrLog)) {
            if (Test-Path -LiteralPath $logFile) { Remove-Item -LiteralPath $logFile -Force -ErrorAction SilentlyContinue }
        }
    } else {
        Write-Host "[DIAGNOSTICS] Preserved server logs due to failures:" -ForegroundColor Yellow
        Write-Host "  STDOUT: $ServerStdoutLog" -ForegroundColor Yellow
        Write-Host "  STDERR: $ServerStderrLog" -ForegroundColor Yellow
    }

    try {
        $reportPayload = [ordered]@{
            pass_count = @($script:Results | Where-Object { $_.Status -eq "PASS" }).Count
            fail_count = $script:FailCount
            warn_count = $script:WarnCount
            checks     = @($script:Results)
            details    = $script:AuditDetails
        }
        [System.IO.File]::WriteAllText($ReportJsonPath, ($reportPayload | ConvertTo-Json -Depth 9), $Utf8NoBom)
    } catch {
        Write-Host "[WARN] Failed writing report JSON: $($_.Exception.Message)" -ForegroundColor Yellow
    }
}

Write-Host ""
Write-Host "============================================================" -ForegroundColor Cyan
$passCount = @($script:Results | Where-Object { $_.Status -eq "PASS" }).Count
Write-Host ("KORTA-MUQA v1.0 E2E & BENCH SUMMARY: {0} PASS | {1} FAIL | {2} WARN" -f $passCount, $script:FailCount, $script:WarnCount) -ForegroundColor $(if ($script:FailCount -eq 0) { "Green" } else { "Red" })
Write-Host "============================================================" -ForegroundColor Cyan

if ($script:FailCount -gt 0) { exit 1 }
exit 0
