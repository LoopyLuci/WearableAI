param(
  [switch]$RunChat
)

$ErrorActionPreference = 'Stop'

function Get-ControlPath {
  if (-not [string]::IsNullOrWhiteSpace($env:MM_HOME)) {
    return Join-Path $env:MM_HOME 'control.json'
  }
  return Join-Path $env:LOCALAPPDATA 'ModelMistress\control.json'
}

function Send-AcpRequest {
  param(
    [System.Diagnostics.Process]$Process,
    [hashtable]$Request,
    [int]$ExpectedId,
    [int]$TimeoutSeconds = 30
  )

  $Process.StandardInput.WriteLine(($Request | ConvertTo-Json -Depth 10 -Compress))
  $notifications = New-Object System.Collections.Generic.List[object]
  $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
  while ((Get-Date) -lt $deadline) {
    $read = $Process.StandardOutput.ReadLineAsync()
    $remaining = [int][Math]::Max(1, ($deadline - (Get-Date)).TotalMilliseconds)
    if (-not $read.Wait($remaining)) {
      throw "ACP response $ExpectedId timed out."
    }

    $line = $read.Result
    if ($null -eq $line) {
      throw "ACP closed stdout before response $ExpectedId."
    }
    $message = $line | ConvertFrom-Json
    if ($message.id -eq $ExpectedId) {
      return @{ response = $message; notifications = $notifications }
    }
    $notifications.Add($message)
  }
  throw "ACP response $ExpectedId timed out."
}

$controlPath = Get-ControlPath
if (-not (Test-Path -LiteralPath $controlPath -PathType Leaf)) {
  throw "ModelMistress control file not found at $controlPath."
}
$control = Get-Content -Raw -LiteralPath $controlPath | ConvertFrom-Json
$baseUri = [Uri]$control.url
if (
  $baseUri.Scheme -ne 'http' -or
  -not $baseUri.IsLoopback -or
  -not [string]::IsNullOrWhiteSpace($baseUri.UserInfo) -or
  -not [string]::IsNullOrWhiteSpace($baseUri.Query) -or
  -not [string]::IsNullOrWhiteSpace($baseUri.Fragment) -or
  $baseUri.AbsolutePath -ne '/'
) {
  throw 'ModelMistress must use a plain HTTP loopback URL with no credentials, query, or path.'
}
if ([string]::IsNullOrWhiteSpace($control.token)) {
  throw 'ModelMistress control file has no token.'
}
$base = $control.url.TrimEnd('/')

$card = Invoke-RestMethod -Uri "$base/.well-known/agent-card.json" -Method Get -TimeoutSec 10
if (
  $card.supportedInterfaces[0].protocolBinding -ne 'JSONRPC' -or
  $card.supportedInterfaces[0].protocolVersion -ne '1.0' -or
  $card.supportedInterfaces[0].url -ne "$base/a2a"
) {
  throw 'A2A agent card did not match the advertised A2A 1.0 JSON-RPC endpoint.'
}

$a2aHeaders = @{ Authorization = "Bearer $($control.token)"; 'A2A-Version' = '1.0' }
$missingId = 'interop-missing-' + [guid]::NewGuid().ToString()
$getTaskBody = [ordered]@{
  jsonrpc = '2.0'
  id = 1
  method = 'GetTask'
  params = @{ id = $missingId }
} | ConvertTo-Json -Depth 8 -Compress
$getTask = Invoke-RestMethod -Uri "$base/a2a" -Method Post -Headers $a2aHeaders -ContentType 'application/json' -Body $getTaskBody -TimeoutSec 15
if ($getTask.error.data[0].reason -ne 'TASK_NOT_FOUND') {
  throw 'A2A GetTask did not return the expected TASK_NOT_FOUND error.'
}

$unsupportedHeaders = @{ Authorization = "Bearer $($control.token)"; 'A2A-Version' = '99.0' }
$unsupportedVersion = Invoke-RestMethod -Uri "$base/a2a" -Method Post -Headers $unsupportedHeaders -ContentType 'application/json' -Body $getTaskBody -TimeoutSec 15
if (-not $unsupportedVersion.error -or $unsupportedVersion.error.message -notmatch 'A2A 1.0') {
  throw 'A2A did not reject the unsupported protocol version.'
}

$unauthenticated = $false
try {
  $null = Invoke-RestMethod -Uri "$base/a2a" -Method Post -Headers @{ 'A2A-Version' = '1.0' } -ContentType 'application/json' -Body $getTaskBody -TimeoutSec 15
} catch {
  if ($_.Exception.Response -and [int]$_.Exception.Response.StatusCode -eq 401) {
    $unauthenticated = $true
  } else {
    throw
  }
}
if (-not $unauthenticated) {
  throw 'A2A accepted a request without bearer authentication.'
}
Write-Output 'A2A external HTTP client: PASS (public card, JSON-RPC error shape, version rejection, and authentication).'

$executable = $env:MODEL_MISTRESS_EXECUTABLE
if ([string]::IsNullOrWhiteSpace($executable)) {
  $command = Get-Command model-mistress -ErrorAction SilentlyContinue
  if ($command) {
    $executable = $command.Source
  } else {
    $executable = Join-Path $env:LOCALAPPDATA 'ModelMistress\bin\model-mistress.exe'
  }
}
if (-not (Test-Path -LiteralPath $executable -PathType Leaf)) {
  throw 'ModelMistress executable not found; set MODEL_MISTRESS_EXECUTABLE to its path.'
}

$startInfo = New-Object System.Diagnostics.ProcessStartInfo
$startInfo.FileName = $executable
$startInfo.Arguments = 'acp'
$startInfo.WorkingDirectory = (Get-Location).Path
$startInfo.UseShellExecute = $false
$startInfo.RedirectStandardInput = $true
$startInfo.RedirectStandardOutput = $true
$startInfo.RedirectStandardError = $true
$process = New-Object System.Diagnostics.Process
$process.StartInfo = $startInfo
if (-not $process.Start()) {
  throw 'Could not start the ModelMistress ACP agent.'
}
$stderrDrain = $process.StandardError.ReadToEndAsync()
$process.StandardInput.AutoFlush = $true

try {
  $initialize = Send-AcpRequest -Process $process -Request @{
    jsonrpc = '2.0'
    id = 1
    method = 'initialize'
    params = @{ protocolVersion = 1; clientCapabilities = @{} }
  } -ExpectedId 1
  if ($initialize.response.result.protocolVersion -ne 1) {
    throw 'ACP initialize negotiated an unexpected protocol version.'
  }

  $session = Send-AcpRequest -Process $process -Request @{
    jsonrpc = '2.0'
    id = 2
    method = 'session/new'
    params = @{ cwd = (Get-Location).Path; mcpServers = @() }
  } -ExpectedId 2
  $sessionId = $session.response.result.sessionId
  if ([string]::IsNullOrWhiteSpace($sessionId)) {
    throw 'ACP session/new returned no session ID.'
  }
  Write-Output 'ACP external stdio client: PASS (initialize and session/new).'

  if ($RunChat) {
    $prompt = Send-AcpRequest -Process $process -Request @{
      jsonrpc = '2.0'
      id = 3
      method = 'session/prompt'
      params = @{
        sessionId = $sessionId
        prompt = @(@{ type = 'text'; text = 'Reply with the exact string ACP-wire-ok.' })
      }
    } -ExpectedId 3 -TimeoutSeconds 180
    if ($prompt.response.error) {
      throw "ACP prompt failed: $($prompt.response.error.message)"
    }
    $chunks = @($prompt.notifications | Where-Object {
      $_.method -eq 'session/update' -and
      $_.params.update.sessionUpdate -eq 'agent_message_chunk' -and
      $_.params.update.content.type -eq 'text' -and
      -not [string]::IsNullOrWhiteSpace($_.params.update.content.text)
    })
    if ($prompt.response.result.stopReason -ne 'end_turn' -or $chunks.Count -eq 0) {
      throw 'ACP prompt did not finish with streamed agent_message_chunk updates.'
    }
    Write-Output "ACP prompt: PASS (end_turn; $($chunks.Count) text chunks)."
  }
} finally {
  if (-not $process.HasExited) {
    $process.StandardInput.Close()
    if (-not $process.WaitForExit(10000)) {
      Stop-Process -Id $process.Id
      throw 'ACP process did not exit after stdin closed.'
    }
  }
  $process.Dispose()
}

if ($RunChat) {
  $sendBody = [ordered]@{
    jsonrpc = '2.0'
    id = 2
    method = 'SendMessage'
    params = @{
      message = @{
        messageId = [guid]::NewGuid().ToString()
        contextId = [guid]::NewGuid().ToString()
        role = 'ROLE_USER'
        parts = @(@{ text = 'Reply with the exact string A2A-wire-ok.' })
      }
    }
  } | ConvertTo-Json -Depth 10 -Compress
  $send = Invoke-RestMethod -Uri "$base/a2a" -Method Post -Headers $a2aHeaders -ContentType 'application/json' -Body $sendBody -TimeoutSec 180
  if (
    $send.result.task.status.state -ne 'TASK_STATE_COMPLETED' -or
    [string]::IsNullOrWhiteSpace($send.result.task.artifacts[0].parts[0].text)
  ) {
    throw "A2A SendMessage did not complete successfully (state=$($send.result.task.status.state))."
  }
  Write-Output 'A2A SendMessage: PASS (completed task with text artifact).'
} else {
  Write-Output 'Chat generation checks skipped; use -RunChat after loading a ModelMistress model.'
}
