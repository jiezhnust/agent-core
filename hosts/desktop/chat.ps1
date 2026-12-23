$ErrorActionPreference = 'Stop'
[Console]::InputEncoding = [System.Text.UTF8Encoding]::new($false)
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)


# 仅在本进程及子进程使用配置中的凭据，不输出或写入文件。
$configPath = Join-Path $env:USERPROFILE '.config\opencode\opencode.json'
function Resolve-ConfigValue([string]$value) {
    if ($value -match '^\{env:([^}]+)\}$') {
        $resolved = [Environment]::GetEnvironmentVariable($Matches[1])
        if (-not $resolved) { throw '配置引用的环境变量不存在。' }
        return $resolved
    }
    return $value
}

$previous = @{}
foreach ($name in @('MODEL_API_URL', 'MODEL_API_KEY', 'MODEL_NAME')) {
    $previous[$name] = [Environment]::GetEnvironmentVariable($name, 'Process')
}
try {
    $config = Get-Content -LiteralPath $configPath -Raw -Encoding UTF8 | ConvertFrom-Json
    $options = $config.provider.vol.options
    $base = (Resolve-ConfigValue $options.baseURL).TrimEnd('/')
    if (-not $base -or -not $options.apiKey) { throw '未找到 vol 模型连接配置。' }
    $env:MODEL_API_URL = if ($base.EndsWith('/chat/completions')) { $base } else { "$base/chat/completions" }
    $env:MODEL_API_KEY = Resolve-ConfigValue $options.apiKey
    $env:MODEL_NAME = 'zhipu/glm-5.4'
    Push-Location $PSScriptRoot
    try {
        & (Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe') run -p agent-desktop --bin chat
        if ($LASTEXITCODE -ne 0) { throw '聊天程序运行失败。' }
    } finally { Pop-Location }
} finally {
    foreach ($name in $previous.Keys) {
        [Environment]::SetEnvironmentVariable($name, $previous[$name], 'Process')
    }
}
