<#
.SYNOPSIS
  Construit l'installateur signé de Ferrite et le publie comme version GitHub.

.DESCRIPTION
  1. Construit l'installateur NSIS et sa signature de mise à jour (.sig).
  2. Construit l'extension VS Code (.vsix) avec ferrite-agent.exe.
  3. Écrit latest.json, que les copies installées lisent pour se mettre à jour.
  4. Avec -Publier : crée la version GitHub vX.Y.Z et y joint ces fichiers (gh doit être connecté).

  La clé privée reste sur cette machine (par défaut %USERPROFILE%\.tauri\ferrite.key) et n'est
  jamais envoyée. La perdre empêche de publier des mises à jour que les copies installées acceptent.

.EXAMPLE
  .\scripts\publier.ps1 -Notes "Corrections" -Publier
.EXAMPLE
  # Essai local : latest.json pointe vers http://127.0.0.1:8765/
  .\scripts\publier.ps1 -UrlBase http://127.0.0.1:8765 -Sortie $env:TEMP\maj
#>
param(
    [string]$Notes = "",
    [string]$Depot = "orpx0lyks-ux/ferrite",
    [string]$Cle = (Join-Path $env:USERPROFILE ".tauri\ferrite.key"),
    # Adresse des fichiers dans latest.json ; par défaut, la version GitHub.
    [string]$UrlBase = "",
    [string]$Sortie = "",
    [switch]$SansConstruire,
    [switch]$Publier
)
$ErrorActionPreference = "Stop"
$racine = Split-Path -Parent $PSScriptRoot
$conf = Get-Content (Join-Path $racine "src-tauri\tauri.conf.json") -Raw | ConvertFrom-Json
$version = $conf.version
$tag = "v$version"

if (-not (Test-Path $Cle)) {
    throw "Clé de signature introuvable : $Cle. La créer avec : npx tauri signer generate -w `"$Cle`""
}

if (-not $SansConstruire) {
    $env:TAURI_SIGNING_PRIVATE_KEY = Get-Content $Cle -Raw
    if ($null -eq $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD) { $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = "" }
    Push-Location $racine
    try {
        npx tauri build
        if ($LASTEXITCODE -ne 0) { throw "La construction a échoué" }
    } finally {
        Pop-Location
        Remove-Item Env:TAURI_SIGNING_PRIVATE_KEY -ErrorAction SilentlyContinue
    }

    # Extension VS Code : même version, avec l'agent sans fenêtre.
    Push-Location (Join-Path $racine "vscode")
    try {
        cargo build --release --bin ferrite-agent --manifest-path (Join-Path $racine "src-tauri\Cargo.toml")
        if ($LASTEXITCODE -ne 0) { throw "La construction de ferrite-agent a échoué" }
        New-Item -ItemType Directory -Force bin | Out-Null
        Copy-Item (Join-Path $racine "src-tauri\target\release\ferrite-agent.exe") bin\ -Force
        npm pkg set "version=$version"
        npm ci --no-fund --no-audit
        Remove-Item *.vsix -ErrorAction SilentlyContinue
        npm run package
        if ($LASTEXITCODE -ne 0) { throw "L'empaquetage de l'extension VS Code a échoué" }
    } finally {
        Pop-Location
    }
}

$dossier = Join-Path $racine "src-tauri\target\release\bundle\nsis"
$setup = Join-Path $dossier "Ferrite_${version}_x64-setup.exe"
$sig = "$setup.sig"
$vsix = Join-Path $racine "vscode\ferrite-agent-win32-x64-$version.vsix"
foreach ($f in $setup, $sig, $vsix) {
    if (-not (Test-Path $f)) { throw "Fichier attendu absent : $f" }
}

if (-not $UrlBase) { $UrlBase = "https://github.com/$Depot/releases/download/$tag" }
$nom = Split-Path -Leaf $setup
$manifeste = [ordered]@{
    version   = $version
    notes     = $Notes
    pub_date  = (Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ssZ")
    platforms = [ordered]@{
        "windows-x86_64" = [ordered]@{
            signature = (Get-Content $sig -Raw).Trim()
            url       = "$($UrlBase.TrimEnd('/'))/$nom"
        }
    }
}
if (-not $Sortie) { $Sortie = $dossier }
New-Item -ItemType Directory -Force $Sortie | Out-Null
$json = Join-Path $Sortie "latest.json"
[IO.File]::WriteAllText($json, ($manifeste | ConvertTo-Json -Depth 5), [Text.UTF8Encoding]::new($false))
if ($Sortie -ne $dossier) { Copy-Item $setup, $sig $Sortie -Force }
Write-Host "Ferrite $version prêt : $Sortie"

if ($Publier) {
    $titre = "Ferrite $version"
    $texte = if ($Notes) { $Notes } else { "Ferrite $version" }
    # Release absente : gh écrit sur stderr, ce que $ErrorActionPreference = 'Stop' prendrait pour une erreur.
    $ErrorActionPreference = 'Continue'
    gh release view $tag --repo $Depot 2>&1 | Out-Null
    $ErrorActionPreference = 'Stop'
    if ($LASTEXITCODE -eq 0) {
        gh release upload $tag $setup $sig $json $vsix --repo $Depot --clobber
    } else {
        gh release create $tag $setup $sig $json $vsix --repo $Depot --title $titre --notes $texte
    }
    if ($LASTEXITCODE -ne 0) { throw "La publication sur GitHub a échoué" }
    Write-Host "Publié : https://github.com/$Depot/releases/tag/$tag"
}
