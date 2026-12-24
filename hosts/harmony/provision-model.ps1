param(
    [Parameter(Mandatory = $true)][string]$Device,
    [string]$Bundle = 'com.zj67.myapplication'
)
$ErrorActionPreference = 'Stop'
$hdc = 'D:\Program Files\Huawei\DevEco Studio\sdk\default\openharmony\toolchains\hdc.exe'
$configPath = Join-Path $env:USERPROFILE '.config\opencode\opencode.json'
$options = (Get-Content -Raw -Encoding UTF8 $configPath | ConvertFrom-Json).provider.vol.options
function Resolve-Setting([string]$value) {
    if ($value -match '^\{env:([^}]+)\}$') { return [Environment]::GetEnvironmentVariable($Matches[1]) }
    return $value
}
$base = (Resolve-Setting $options.baseURL).TrimEnd('/')
$key = Resolve-Setting $options.apiKey
if (-not $base.StartsWith('https://') -or -not $key) { throw 'Missing HTTPS model endpoint or API key' }
$url = if ($base.EndsWith('/chat/completions')) { $base } else { "$base/chat/completions" }
$tempFile = [IO.Path]::GetTempFileName()
try {
    $json = @{ url = $url; apiKey = $key; model = 'zhipu/glm-5.4' } | ConvertTo-Json -Compress
    [IO.File]::WriteAllText($tempFile, $json, [Text.UTF8Encoding]::new($false))
    & $hdc -t $Device file send -b $Bundle $tempFile './data/storage/el2/base/haps/entry/files/model.local.json'
    if ($LASTEXITCODE -ne 0) { throw 'Model configuration transfer failed' }
} finally {
    Remove-Item -LiteralPath $tempFile -ErrorAction SilentlyContinue
}
