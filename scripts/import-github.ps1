<#
.SYNOPSIS
    Bulk import and mirror all GitHub repositories into Passi Git (local or production).

.EXAMPLE
    .\scripts\import-github.ps1 -ServerUrl "https://git.passi.cloud" -PassiGitToken "pgit_..." -GitHubToken "ghp_..." -DryRun
    .\scripts\import-github.ps1 -ServerUrl "https://git.passi.cloud" -PassiGitToken "pgit_..." -GitHubToken "ghp_..."
#>
param(
    [string]$ServerUrl = "http://127.0.0.1:5094",
    [string]$PassiGitToken = $env:PASSI_GIT_TOKEN,
    [string]$GitHubToken = $env:GITHUB_TOKEN,
    [string]$TargetOwner = "",
    [switch]$IncludePrivate = $true,
    [switch]$IncludeForks = $false,
    [switch]$IncludeOrgs = $false,
    [switch]$DryRun = $false,
    [switch]$NoSyncNow = $false
)

$ErrorActionPreference = "Stop"
$url = "$($ServerUrl.TrimEnd('/'))/api/import/github"

$headers = @{ "Content-Type" = "application/json" }
if ($PassiGitToken) {
    $headers["Authorization"] = "Bearer $PassiGitToken"
}

$body = @{
    include_private = [bool]$IncludePrivate
    include_forks   = [bool]$IncludeForks
    include_orgs    = [bool]$IncludeOrgs
    dry_run         = [bool]$DryRun
    sync_now        = -not [bool]$NoSyncNow
}
if ($GitHubToken) {
    $body["github_token"] = $GitHubToken
}
if ($TargetOwner) {
    $body["target_owner"] = $TargetOwner
}

Write-Host "Calling $url (dry_run=$($body.dry_run))..."
$response = Invoke-RestMethod -Method Post -Uri $url -Headers $headers -Body ($body | ConvertTo-Json)

Write-Host "Discovered: $($response.discovered_count)"
if (-not $response.dry_run) {
    Write-Host "Imported: $($response.imported) | Updated: $($response.updated) | Skipped Native: $($response.skipped_native) | Errors: $($response.errors)"
    if ($response.errors -gt 0) {
        $response.results | Where-Object { $_.status -eq "error" } | Format-Table owner, name, error -AutoSize
    }
} else {
    $response.discovered | Format-Table owner, name, visibility, default_branch, existing_mode -AutoSize
}
