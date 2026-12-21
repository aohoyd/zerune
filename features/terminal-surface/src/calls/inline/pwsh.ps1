# Without a line reader the composer offers the editable transcript instead.
if (-not (Get-Module PSReadLine)) { Import-Module PSReadLine -ErrorAction SilentlyContinue }
if (Test-Path Function:\PSConsoleHostReadLine) {
  $global:__zerunePrompt = $function:prompt
  $global:__zeruneReadLine = $function:PSConsoleHostReadLine
  $global:__zeruneRan = $false
  function global:prompt {
    $ok = $?
    $code = if ($ok) { 0 } elseif ($LASTEXITCODE) { $LASTEXITCODE } else { 1 }
    $e = [char]27; $a = [char]7
    $done = if ($global:__zeruneRan) { "$e]133;D;$code;z$a" } else { '' }
    $global:__zeruneRan = $false
    $done + "$e]133;A;z$a" + (& $global:__zerunePrompt)
  }
  function global:PSConsoleHostReadLine {
    $line = & $global:__zeruneReadLine
    if (-not [string]::IsNullOrWhiteSpace($line)) {
      $global:__zeruneRan = $true
      $encoded = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($line))
      [Console]::Write("$([char]27)]133;C;z=$encoded$([char]7)")
    }
    $line
  }
}
