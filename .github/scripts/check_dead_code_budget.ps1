# Dead-code allow budget (P8-06, issue #266).
#
# The cleanup removed the blanket #[allow(dead_code)] attributes from
# crates/app so the compiler's dead-code warnings point at seams that are
# genuinely unwired again. This guard keeps a new blanket allow from
# silently re-suppressing that signal: the budget is the number of
# allow(dead_code) attributes this audit intentionally left in place.
$ErrorActionPreference = 'Stop'

$budget = 0
$appSrc = Join-Path (Join-Path $PSScriptRoot '..\..') 'crates\app\src'
$hits = @(
    Get-ChildItem -Path $appSrc -Recurse -File -Filter '*.rs' |
        Select-String -Pattern 'allow\(dead_code'
)

if ($hits.Count -gt $budget) {
    Write-Host "error: allow(dead_code) count $($hits.Count) exceeds the budget of $budget"
    $hits | ForEach-Object {
        Write-Host ("  " + $_.Path + ":" + $_.LineNumber + ": " + $_.Line.Trim())
    }
    exit 1
}

Write-Host "dead-code allow budget: $($hits.Count)/$budget"
