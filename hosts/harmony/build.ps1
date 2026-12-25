$ErrorActionPreference = 'Stop'
$node = 'D:\Program Files\Huawei\DevEco Studio\tools\node\node.exe'
$hvigor = 'D:\Program Files\Huawei\DevEco Studio\tools\hvigor\bin\hvigorw.js'
$ohpm = 'D:\Program Files\Huawei\DevEco Studio\tools\ohpm\bin\ohpm.bat'
$env:JAVA_HOME = 'D:\Program Files\Huawei\DevEco Studio\jbr'
$env:DEVECO_SDK_HOME = 'D:\Program Files\Huawei\DevEco Studio\sdk'
$env:NODE_HOME = Split-Path $node
$native = Join-Path $env:DEVECO_SDK_HOME 'default\openharmony\native'
$env:CC_aarch64_unknown_linux_ohos = Join-Path $native 'llvm\bin\clang.exe'
$env:AR_aarch64_unknown_linux_ohos = Join-Path $native 'llvm\bin\llvm-ar.exe'
$env:CC_SHELL_ESCAPED_FLAGS = '1'
$env:CFLAGS_aarch64_unknown_linux_ohos = '--target=aarch64-linux-ohos --sysroot="' + (Join-Path $native 'sysroot').Replace('\', '/') + '"'
$cargo = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'
$logDir = Join-Path $PSScriptRoot 'build-logs'
New-Item -ItemType Directory -Force $logDir | Out-Null

Push-Location $PSScriptRoot
try {
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot '../../agents/yangming/avatar.jpg') -Destination (Join-Path $PSScriptRoot 'entry/src/main/resources/base/media/yangming_avatar.jpg')
    # Windows PowerShell treats native stderr as an error record, even on success.
    # Check native exit codes explicitly while still capturing both output streams.
    $ErrorActionPreference = 'Continue'
    & $cargo build -p agent-harmony-bridge --target aarch64-unknown-linux-ohos 2>&1 |
        ForEach-Object { "$_" } | Tee-Object (Join-Path $logDir 'rust.log')
    if ($LASTEXITCODE -ne 0) { throw 'Rust build failed' }
    & $ohpm install 2>&1 | ForEach-Object { "$_" } | Tee-Object (Join-Path $logDir 'ohpm.log')
    if ($LASTEXITCODE -ne 0) { throw 'OHPM install failed' }
    & $node $hvigor assembleHap --mode module -p 'module=entry@default' -p 'product=default' -p 'buildMode=debug' --no-daemon 2>&1 |
        ForEach-Object { "$_" } | Tee-Object (Join-Path $logDir 'hap.log')
    if ($LASTEXITCODE -ne 0) { throw 'HAP build failed' }
} finally {
    $ErrorActionPreference = 'Stop'
    Pop-Location
}
