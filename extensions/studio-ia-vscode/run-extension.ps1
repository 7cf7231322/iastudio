$OutputEncoding = [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$ErrorActionPreference = 'Stop'
try {
    & (Join-Path $PSScriptRoot 'studio-ia.ps1') run -Task $env:STUDIO_IA_TASK -SkipClaude -Apply:($env:STUDIO_IA_APPLY -eq '1')
} catch {
    [Console]::Error.WriteLine($_.Exception.Message)
    exit 1
}
