<#
.SYNOPSIS
  Démarre llama-server avec Qwen3-Coder pour Ferrite (http://127.0.0.1:8080/v1).
.DESCRIPTION
  Ne télécharge rien. Cherche llama-server dans le PATH, puis celui qu'installe Ollama,
  et le modèle dans les dossiers habituels. Le serveur n'écoute que sur cette machine.
.EXAMPLE
  .\scripts\demarrer-modele.ps1 -Modele D:\Modeles\Qwen3-Coder-30B-A3B-Instruct-Q4_K_M.gguf
#>
param(
    [string]$Modele,
    [string]$Serveur,
    [int]$Contexte = 32768,
    [int]$Port = 8080,
    [int]$CouchesGpu = 999
)
$ErrorActionPreference = 'Stop'

if (-not $Serveur) {
    $cmd = Get-Command llama-server -ErrorAction SilentlyContinue
    $ollama = Join-Path $env:LOCALAPPDATA 'Programs\Ollama\lib\ollama\llama-server.exe'
    if ($cmd) { $Serveur = $cmd.Source }
    elseif (Test-Path $ollama) { $Serveur = $ollama }
    else {
        Write-Host "llama-server est introuvable. Installer llama.cpp (version Windows CUDA) :"
        Write-Host "  https://github.com/ggml-org/llama.cpp/releases"
        Write-Host "puis relancer avec -Serveur C:\chemin\llama-server.exe"
        exit 1
    }
}
if (-not (Test-Path $Serveur)) { throw "Fichier absent : $Serveur" }

# Le llama-server d'Ollama range son module CUDA à part : sans cela, il n'utilise que le processeur.
$cuda = Join-Path (Split-Path $Serveur) 'cuda_v13'
if (Test-Path (Join-Path $cuda 'ggml-cuda.dll')) {
    $env:GGML_BACKEND_PATH = Join-Path $cuda 'ggml-cuda.dll'
    $env:PATH = "$cuda;$env:PATH"
}

if (-not $Modele) {
    $dossiers = @(
        (Join-Path $PSScriptRoot '..\models'),
        (Join-Path $HOME '.lmstudio\models'),
        (Join-Path $HOME '.cache\huggingface\hub'),
        (Join-Path $env:LOCALAPPDATA 'llama.cpp')
    ) | Where-Object { Test-Path $_ }
    if ($dossiers) {
        $Modele = Get-ChildItem $dossiers -Recurse -File -Filter '*Qwen3-Coder-30B*Q4_K_M*.gguf' -ErrorAction SilentlyContinue |
            Select-Object -First 1 -ExpandProperty FullName
    }
}
if (-not $Modele -or -not (Test-Path $Modele)) {
    Write-Host "Modèle introuvable : Qwen3-Coder-30B-A3B-Instruct-Q4_K_M.gguf (environ 18,6 Go)."
    Write-Host "Le placer dans le dossier « models » du projet, ou indiquer son emplacement avec -Modele."
    exit 1
}

if (Get-NetTCPConnection -LocalPort $Port -State Listen -ErrorAction SilentlyContinue) {
    throw "Le port $Port est déjà utilisé. Choisir un autre port avec -Port, puis le reporter dans les paramètres de Ferrite."
}

Write-Host "Serveur : $Serveur"
Write-Host "Modèle  : $Modele"
Write-Host "Adresse : http://127.0.0.1:$Port/v1 (Ctrl+C pour arrêter)"

# Cache KV en q8_0 : divise par deux la mémoire du contexte, pour tenir dans 24 Go.
& $Serveur --model $Modele --alias 'Qwen3-Coder-30B-A3B-Instruct' --host 127.0.0.1 --port $Port `
    --ctx-size $Contexte --n-gpu-layers $CouchesGpu --flash-attn on --cache-type-k q8_0 --cache-type-v q8_0 `
    --parallel 1 --jinja
exit $LASTEXITCODE
