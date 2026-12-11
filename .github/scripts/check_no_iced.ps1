<#
.SYNOPSIS
  Fail if the legacy `iced` toolkit leaks into a kept (toolkit-free) crate.

.DESCRIPTION
  Scans the .rs and .toml files under each kept crate for an `iced`
  reference in code: a Rust path/import (`use iced::...`, `iced::Task`,
  `extern crate iced`) or a Cargo dependency/feature entry. Comments
  (`//`, `///`, `//!`, `/* */`) and Rust string/char literals are stripped
  first, so doc comments that merely state a crate has no `iced`
  dependency are not references. Line numbers are preserved.

  Explicit exceptions live in $Exceptions below (empty is the target).
  Each entry needs Path, Pattern and a Reason naming its issue.
  See docs-internal/decisions/toolkit-boundaries.md.

  Runs under Windows PowerShell 5.1+ and PowerShell 7 (pwsh).
  Exit code 0 = clean, 1 = leak or missing kept directory.
#>
[CmdletBinding()]
param(
    [string]$RepoRoot
)

$ErrorActionPreference = 'Stop'

# Kept crates (issue #103): domain crates shared by both binaries.
# crates/translation-session is the GPUI session entity; it may use
# GPUI but must not reference the legacy `iced` toolkit.
$KeptDirs = @(
    'model'
    'settings'
    'mmtl'
    'translation'
    'engine-pool'
    'crates/page-decode'
    'crates/translation-session'
)

# Explicit, individually justified exceptions only. Empty is the target.
# Format: @{ Path = 'model/src/example.rs'; Pattern = '(?i)\biced\b';
#            Reason = 'why this is not a leak (issue #NNN)' }
$Exceptions = @()

$Pattern = '(?i)\biced\b'

function Strip-RustNonCode {
    param([string]$Text)
    $sb = New-Object System.Text.StringBuilder
    $len = $Text.Length
    $i = 0
    while ($i -lt $len) {
        $c = $Text[$i]
        $next = [char]0
        if ($i + 1 -lt $len) { $next = $Text[$i + 1] }

        # Line comment (incl. /// and //! doc comments): blank to end of line.
        if ($c -eq '/' -and $next -eq '/') {
            while ($i -lt $len -and $Text[$i] -ne "`n") {
                [void]$sb.Append(' ')
                $i++
            }
            continue
        }

        # Block comment (Rust block comments nest): blank, keep newlines.
        if ($c -eq '/' -and $next -eq '*') {
            $depth = 1
            [void]$sb.Append(' '); [void]$sb.Append(' ')
            $i += 2
            while ($i -lt $len -and $depth -gt 0) {
                if ($Text[$i] -eq '/' -and $i + 1 -lt $len -and $Text[$i + 1] -eq '*') {
                    $depth++
                    [void]$sb.Append(' '); [void]$sb.Append(' ')
                    $i += 2
                } elseif ($Text[$i] -eq '*' -and $i + 1 -lt $len -and $Text[$i + 1] -eq '/') {
                    $depth--
                    [void]$sb.Append(' '); [void]$sb.Append(' ')
                    $i += 2
                } else {
                    if ($Text[$i] -eq "`n") { [void]$sb.Append("`n") } else { [void]$sb.Append(' ') }
                    $i++
                }
            }
            continue
        }

        # Raw string: r"..."#, r##"..."##, br"..."# (content is not code).
        if ($c -eq 'r') {
            $prevOk = $false
            if ($i -eq 0) {
                $prevOk = $true
            } elseif ($Text[$i - 1] -notmatch '[A-Za-z0-9_]') {
                $prevOk = $true
            } elseif ($Text[$i - 1] -eq 'b' -and ($i -eq 1 -or $Text[$i - 2] -notmatch '[A-Za-z0-9_]')) {
                $prevOk = $true
            }
            $hashCount = 0
            $j = $i + 1
            while ($j -lt $len -and $Text[$j] -eq '#') { $hashCount++; $j++ }
            if ($prevOk -and $j -lt $len -and $Text[$j] -eq '"') {
                for ($k = $i; $k -le $j; $k++) { [void]$sb.Append(' ') }
                $i = $j + 1
                while ($i -lt $len) {
                    if ($Text[$i] -eq '"') {
                        $ok = $true
                        for ($m = 0; $m -lt $hashCount; $m++) {
                            if ($i + 1 + $m -ge $len -or $Text[$i + 1 + $m] -ne '#') { $ok = $false; break }
                        }
                        if ($ok) {
                            for ($k = 0; $k -le $hashCount; $k++) { [void]$sb.Append(' ') }
                            $i += $hashCount + 1
                            break
                        }
                        [void]$sb.Append(' ')
                        $i++
                    } else {
                        if ($Text[$i] -eq "`n") { [void]$sb.Append("`n") } else { [void]$sb.Append(' ') }
                        $i++
                    }
                }
                continue
            }
        }

        # String literal (content is not code).
        if ($c -eq '"') {
            [void]$sb.Append(' ')
            $i++
            while ($i -lt $len) {
                if ($Text[$i] -eq '\') {
                    [void]$sb.Append(' ')
                    $i++
                    if ($i -lt $len) {
                        if ($Text[$i] -eq "`n") { [void]$sb.Append("`n") } else { [void]$sb.Append(' ') }
                        $i++
                    }
                } elseif ($Text[$i] -eq '"') {
                    [void]$sb.Append(' ')
                    $i++
                    break
                } else {
                    if ($Text[$i] -eq "`n") { [void]$sb.Append("`n") } else { [void]$sb.Append(' ') }
                    $i++
                }
            }
            continue
        }

        # Char literal ('x', '\"', '\u{...}'): blank it. A lone ' is a
        # lifetime start ('static, &'a str), so copy it through.
        if ($c -eq '''') {
            $isChar = $false
            $end = -1
            if ($i + 1 -lt $len) {
                $j = $i + 1
                if ($Text[$j] -eq '\') {
                    $j++
                    if ($j -lt $len -and $Text[$j] -eq 'u') {
                        $j++
                        if ($j -lt $len -and $Text[$j] -eq '{') {
                            while ($j -lt $len -and $Text[$j] -ne '}') { $j++ }
                            if ($j -lt $len) { $j++ }
                        }
                    } elseif ($j -lt $len -and $Text[$j] -eq 'x') {
                        $j++
                        $cnt = 0
                        while ($j -lt $len -and $cnt -lt 2 -and $Text[$j] -match '[0-9A-Fa-f]') { $j++; $cnt++ }
                    } elseif ($j -lt $len) {
                        $j++
                    }
                } elseif ($Text[$j] -ne '''' -and $Text[$j] -ne "`n") {
                    $j++
                } else {
                    $j = -1
                }
                if ($j -ge 0 -and $j -lt $len -and $Text[$j] -eq '''') {
                    $isChar = $true
                    $end = $j
                }
            }
            if ($isChar) {
                for ($k = $i; $k -le $end; $k++) { [void]$sb.Append(' ') }
                $i = $end + 1
                continue
            }
            [void]$sb.Append($c)
            $i++
            continue
        }

        [void]$sb.Append($c)
        $i++
    }
    return $sb.ToString()
}

function Strip-TomlComments {
    param([string]$Text)
    # Keep string contents (a dependency/feature named "iced" must match);
    # blank only '#' comments outside strings. Handles basic/literal and
    # triple-quoted strings so a '#' inside a string starts no comment.
    $sb = New-Object System.Text.StringBuilder
    $len = $Text.Length
    $i = 0
    $inString = $false
    $triple = $false
    $quote = [char]0
    while ($i -lt $len) {
        $c = $Text[$i]
        if (-not $inString) {
            if ($c -eq '#') {
                while ($i -lt $len -and $Text[$i] -ne "`n") {
                    [void]$sb.Append(' ')
                    $i++
                }
                continue
            }
            if ($c -eq '"' -or $c -eq '''') {
                $quote = $c
                if ($i + 2 -lt $len -and $Text[$i + 1] -eq $c -and $Text[$i + 2] -eq $c) {
                    $triple = $true
                    [void]$sb.Append($c); [void]$sb.Append($c); [void]$sb.Append($c)
                    $i += 3
                } else {
                    $triple = $false
                    [void]$sb.Append($c)
                    $i++
                }
                $inString = $true
                continue
            }
            [void]$sb.Append($c)
            $i++
            continue
        }
        # Inside a string: copy verbatim until its closing quote.
        if ($triple) {
            if ($c -eq $quote -and $i + 2 -lt $len -and $Text[$i + 1] -eq $quote -and $Text[$i + 2] -eq $quote) {
                [void]$sb.Append($c); [void]$sb.Append($c); [void]$sb.Append($c)
                $i += 3
                $inString = $false
            } else {
                [void]$sb.Append($c)
                $i++
            }
            continue
        }
        [void]$sb.Append($c)
        $i++
        if ($quote -eq '"' -and $c -eq '\' -and $i -lt $len) {
            [void]$sb.Append($Text[$i])
            $i++
        } elseif ($c -eq $quote -or $c -eq "`n") {
            $inString = $false
        }
    }
    return $sb.ToString()
}

if ([string]::IsNullOrEmpty($RepoRoot)) {
    if (-not [string]::IsNullOrEmpty($PSScriptRoot)) {
        $RepoRoot = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
    } else {
        $RepoRoot = (Get-Location).Path
    }
}
$rootPath = [System.IO.Path]::GetFullPath($RepoRoot)

$hits = @()
$missing = @()
$scanned = 0

foreach ($dir in $KeptDirs) {
    $dirPath = Join-Path $rootPath $dir
    if (-not (Test-Path -LiteralPath $dirPath)) {
        $missing += $dir
        continue
    }
    $files = Get-ChildItem -LiteralPath $dirPath -Recurse -File |
        Where-Object {
            $_.Extension -in @('.rs', '.toml') -and
            $_.FullName -notmatch '[\\/]target[\\/]'
        }
    foreach ($file in $files) {
        $scanned++
        $rel = $file.FullName.Substring($rootPath.Length).TrimStart('\', '/') -replace '\\', '/'
        $text = [System.IO.File]::ReadAllText($file.FullName)
        if ($file.Extension -eq '.toml') {
            $stripped = Strip-TomlComments $text
        } else {
            $stripped = Strip-RustNonCode $text
        }
        $lines = $stripped -split "`n"
        for ($idx = 0; $idx -lt $lines.Count; $idx++) {
            $line = $lines[$idx]
            if ($line -match $Pattern) {
                $suppressed = $false
                foreach ($ex in $Exceptions) {
                    if ($rel -eq $ex.Path -and $line -match $ex.Pattern) {
                        $suppressed = $true
                        break
                    }
                }
                if (-not $suppressed) {
                    $hits += "${rel}:$($idx + 1): $($line.Trim())"
                }
            }
        }
    }
}

foreach ($dir in $missing) {
    Write-Host "FAIL missing kept directory: $dir"
}
foreach ($hit in $hits) {
    Write-Host "FAIL iced reference in kept crate: $hit"
}

if ($missing.Count -gt 0 -or $hits.Count -gt 0) {
    Write-Host "check_no_iced: FAILED ($($hits.Count) leak(s), $($missing.Count) missing directory(ies), $scanned file(s) scanned, $($Exceptions.Count) exception(s))."
    exit 1
}

Write-Host "check_no_iced: OK - scanned $scanned .rs/.toml file(s) under $($KeptDirs -join ', '); no iced references ($($Exceptions.Count) exception(s))."
exit 0