# Package the canonical public runtime CLI with STEP and all required license
# notices. Exercise the exact zip a user unpacks, outside the source tree and
# with spaces in the path, offline and without an account.
param([string]$Tag)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$root = Split-Path $PSScriptRoot
$targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root 'runtime\target' }
$exe = Join-Path $targetDir 'release\ink.exe'
$zip = Join-Path $root 'ink-windows-x86_64.zip'

$licenseFiles = @(
    'LICENSE',
    'plugins\step\LICENSE',
    'plugins\step\NOTICE',
    'plugins\step\ATTRIBUTION.md'
)

$stage = [IO.Directory]::CreateTempSubdirectory('Ink CLI Stage ')
try {
    Copy-Item -LiteralPath $exe -Destination (Join-Path $stage.FullName 'ink.exe')
    foreach ($rel in $licenseFiles) {
        $src = Join-Path $root $rel
        if (-not (Test-Path -LiteralPath $src -PathType Leaf)) {
            throw "Missing required license notice for Windows archive: $rel"
        }
        $dst = Join-Path $stage.FullName $rel
        New-Item -ItemType Directory -Path (Split-Path $dst) -Force | Out-Null
        Copy-Item -LiteralPath $src -Destination $dst
    }
    Compress-Archive -LiteralPath (Join-Path $stage.FullName 'ink.exe'), (Join-Path $stage.FullName 'LICENSE'), (Join-Path $stage.FullName 'plugins') -DestinationPath $zip -Force
} finally {
    $stage.Delete($true)
}

$test = [IO.Directory]::CreateTempSubdirectory('Ink CLI ')
$savedEnv = @{}
foreach ($name in @('INK_NO_PLUGINS', 'INK_OFFLINE', 'INK_CLOUD_API_KEY', 'INK_BIN', 'INK_ENGINE_BIN', 'INK_PATH', 'INK_PLUGINS')) {
    $savedEnv[$name] = [Environment]::GetEnvironmentVariable($name, 'Process')
}
try {
    Expand-Archive -LiteralPath $zip -DestinationPath $test.FullName
    foreach ($rel in @('ink.exe') + $licenseFiles) {
        $extracted = Join-Path $test.FullName $rel
        if (-not (Test-Path -LiteralPath $extracted -PathType Leaf) -or (Get-Item -LiteralPath $extracted).Length -le 0) {
            throw "Packaged archive is missing or empty: $rel"
        }
    }
    Copy-Item -LiteralPath "$root\kernel\examples\phone-stand.ink" -Destination $test.FullName
    $env:INK_NO_PLUGINS = '1'
    $env:INK_OFFLINE = '1'
    foreach ($name in @('INK_CLOUD_API_KEY', 'INK_BIN', 'INK_ENGINE_BIN', 'INK_PATH', 'INK_PLUGINS')) {
        [Environment]::SetEnvironmentVariable($name, $null, 'Process')
    }
    Push-Location $test.FullName
    try {
        $version = (.\ink.exe --version | Out-String).Trim()
        Write-Host $version
        if ($version -cnotmatch '^ink-runtime (\d+\.\d+\.\d+) share \d+ \+step \(kernel ink (\d+\.\d+\.\d+)\)$' -or $Matches[1] -cne $Matches[2]) {
            throw "Unexpected ink --version banner: $version"
        }
        $builtVersion = $Matches[1]
        if ($Tag -and ($Tag -cnotmatch '^v(\d+\.\d+\.\d+)$' -or $builtVersion -cne $Matches[1])) {
            throw "Built $version for $Tag"
        }

        $caps = .\ink.exe capabilities --json | ConvertFrom-Json
        if (-not $caps.ok -or $caps.schema_version -ne 1 -or $caps.binary_version -cne $version -or -not $caps.manifest_digest) {
            throw "Unexpected capabilities manifest header for $version"
        }
        $requiredCommands = @('bom', 'buy', 'capabilities', 'check', 'describe', 'drawing', 'engine', 'mcp', 'parts', 'print', 'share', 'shop', 'solve', 'step', 'verify')
        $missingCommands = @($requiredCommands | Where-Object { $caps.commands -cnotcontains $_ })
        if ($missingCommands.Count -gt 0) {
            throw "Packaged CLI is missing required commands: $($missingCommands -join ', ')"
        }
        $availableOps = @($caps.operations | Where-Object { $_.available -eq $true } | ForEach-Object { $_.id })
        $requiredOps = @('describe', 'parts', 'share.export', 'verify.dfm', 'bom.inspect', 'buy.plan', 'drawing', 'print.fit', 'step.export')
        $missingOps = @($requiredOps | Where-Object { $availableOps -cnotcontains $_ })
        if ($missingOps.Count -gt 0) {
            throw "Packaged CLI is missing required operations: $($missingOps -join ', ')"
        }

        .\ink.exe engine --version
        $part = .\ink.exe describe phone-stand.ink | ConvertFrom-Json
        if (-not $part.ok -or $part.require.verdict -ne 'passed' -or $part.bodies.Count -ne 2) {
            throw 'The packaged CLI could not describe the phone stand and verify its requirements.'
        }
        $bom = .\ink.exe bom inspect phone-stand.ink --json | ConvertFrom-Json
        if (-not $bom.passed) {
            throw 'The packaged CLI could not inspect the phone stand BOM offline.'
        }
        $plan = .\ink.exe buy plan phone-stand.ink --json | ConvertFrom-Json
        if (-not $plan.passed) {
            throw 'The packaged CLI could not run local purchasing offline.'
        }
        $stepOut = .\ink.exe step export phone-stand.ink --out phone-stand.step | ConvertFrom-Json
        if (-not $stepOut.ok -or -not $stepOut.verified -or -not (Test-Path -LiteralPath 'phone-stand.step' -PathType Leaf) -or (Get-Item -LiteralPath 'phone-stand.step').Length -le 0) {
            throw 'The packaged CLI could not export and verify STEP offline.'
        }
        $draw = .\ink.exe drawing phone-stand.ink --out sheets --json | ConvertFrom-Json
        if (-not $draw.passed) {
            throw 'The packaged CLI could not export drawings offline.'
        }
        $mcpReq = @(
            '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"smoke","version":"0"}}}'
            '{"jsonrpc":"2.0","method":"notifications/initialized"}'
            '{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}'
        )
        $mcpLines = @($mcpReq | .\ink.exe mcp | Where-Object { $_.Trim() } | ForEach-Object { $_ | ConvertFrom-Json })
        $mcpTools = @($mcpLines | Where-Object { $_.id -eq 2 } | ForEach-Object { $_.result.tools } | ForEach-Object { $_.name })
        if ($mcpTools -cnotcontains 'ink_run' -or $mcpTools -cnotcontains 'ink_write') {
            throw 'The packaged CLI MCP server did not expose ink_run and ink_write offline.'
        }
    } finally {
        Pop-Location
    }
} finally {
    foreach ($entry in $savedEnv.GetEnumerator()) {
        [Environment]::SetEnvironmentVariable($entry.Key, $entry.Value, 'Process')
    }
    $test.Delete($true)
}
