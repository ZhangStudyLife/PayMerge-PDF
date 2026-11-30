$ErrorActionPreference = 'Stop'
$packageId = 'ZhangStudyLife.PayMerge-PDF'
$repository = 'ZhangStudyLife/PayMerge-PDF'
$release = gh api "repos/$repository/releases/latest" | ConvertFrom-Json
if ($LASTEXITCODE -ne 0) { throw 'Could not read the latest release.' }
if ($release.draft -or $release.prerelease -or $release.tag_name -notmatch '^v(0|[1-9]\d*)(\.(0|[1-9]\d*)){2}$') {
    throw 'The latest release must be a public stable version.'
}
$version = $release.tag_name.Substring(1)
$installerName = "PayMerge-PDF-$($release.tag_name)-windows-x64.exe"
$checksumName = "$installerName.sha256"
$checksum = $release.assets | Where-Object name -eq $checksumName
if (!$checksum) {
    Write-Output "Release $version has no $checksumName. Waiting for a release with a checksum."
    return
}
$installer = $release.assets | Where-Object name -eq $installerName
$url = "https://github.com/$repository/releases/download/$($release.tag_name)/$installerName"
if ($installer.browser_download_url -ne $url -or $checksum.browser_download_url -ne "$url.sha256") {
    throw 'Unexpected release asset URL.'
}
$checksumFile = Join-Path $env:RUNNER_TEMP $checksumName
Invoke-WebRequest -Uri "$url.sha256" -OutFile $checksumFile
$line = (Get-Content -LiteralPath $checksumFile -Raw).Trim()
$match = [regex]::Match($line, '^([a-fA-F0-9]{64})  ' + [regex]::Escape($installerName) + '$')
if (!$match.Success -or $installer.digest -ne "sha256:$($match.Groups[1].Value)") {
    throw 'Release checksum and GitHub asset digest disagree.'
}
$digest = $match.Groups[1].Value

$upstreamPath = 'manifests/z/ZhangStudyLife/PayMerge-PDF'
$versions = Invoke-RestMethod -Uri "https://api.github.com/repos/microsoft/winget-pkgs/contents/$upstreamPath" -SkipHttpErrorCheck -StatusCodeVariable status
if ($status -eq 404) {
    Write-Output "Waiting for $packageId to be accepted in microsoft/winget-pkgs."
    return
}
if ($status -ne 200) { throw "Could not read the WinGet package versions (HTTP $status)." }
if ($versions.name -contains $version) {
    Write-Output "WinGet already has $packageId $version."
    return
}
$title = "New version: $packageId version $version"
$prs = gh pr list --repo microsoft/winget-pkgs --state open --search ('in:title "' + $packageId + ' version ' + $version + '"') --json title | ConvertFrom-Json
if ($LASTEXITCODE -ne 0) { throw 'Could not check open WinGet PRs.' }
if ($prs.title -contains $title) {
    Write-Output "An update PR already exists for $packageId $version."
    return
}

$creator = Join-Path $env:RUNNER_TEMP 'wingetcreate.exe'
Invoke-WebRequest -Uri 'https://github.com/microsoft/winget-create/releases/download/v1.28.1.0/wingetcreate.exe' -OutFile $creator
if ((Get-FileHash -LiteralPath $creator -Algorithm SHA256).Hash -ne '63d980ba79e97042395bd6eb5992c2db9e01e9e7a8a22958a95c288f27310413') {
    throw 'WinGet Manifest Creator checksum mismatch.'
}
$output = Join-Path $env:RUNNER_TEMP 'winget'
& $creator update $packageId --urls "$url|x64" --version $version --out $output
if ($LASTEXITCODE -ne 0) { throw 'WinGet manifest generation failed.' }
$installers = @(Get-ChildItem -LiteralPath $output -Recurse -Filter '*.installer.yaml')
if ($installers.Count -ne 1) { throw 'Expected one WinGet installer manifest.' }
$manifest = Get-Content -LiteralPath $installers[0].FullName -Raw
$actual = [regex]::Match($manifest, '(?im)^\s*InstallerSha256:\s*([0-9a-f]{64})\s*$')
if (!$actual.Success -or $actual.Groups[1].Value -ne $digest) {
    throw 'WinGet installer manifest checksum does not match the release.'
}
$directory = $installers[0].DirectoryName
winget validate --manifest $directory --disable-interactivity
if ($LASTEXITCODE -ne 0) { throw 'WinGet manifest validation failed.' }
"directory=$directory" >> $env:GITHUB_OUTPUT
"title=$title" >> $env:GITHUB_OUTPUT
