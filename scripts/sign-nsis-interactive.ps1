# Interactive eSigner sign for StreamSalvage NSIS setup.
# -CheckOnly skips signing and only checks the signed file.
param([switch]$CheckOnly)

$name = "StreamSalvage_1.0.4_x64-setup.exe"
$nsis = "C:\my_repo\StreamSalvage\src-tauri\target\release\bundle\nsis"
$out = "$nsis\signed"
$signed = "$out\$name"

# CodeSignTool exits with 0 even when signing fails, so look at the file itself.
# Returns what is wrong with it, or nothing when it is good.
function Get-SigningProblem([string]$path, [datetime]$notBefore) {
  if (-not (Test-Path $path)) { return "No signed file was created." }
  if ((Get-Item $path).LastWriteTime -lt $notBefore) { return "The signed file is an old one; no new one was created." }
  $signature = Get-AuthenticodeSignature $path
  if (-not $signature.SignerCertificate) { return "The file has no signature." }
  # Windows can call a signature valid without asking whether the certificate was revoked.
  $chain = New-Object Security.Cryptography.X509Certificates.X509Chain
  $chain.ChainPolicy.RevocationMode = "Online"
  $chain.ChainPolicy.RevocationFlag = "EndCertificateOnly"
  # An expired certificate is fine when the signature is timestamped, which is checked below.
  $chain.ChainPolicy.VerificationFlags = "IgnoreNotTimeValid"
  if (-not $chain.Build($signature.SignerCertificate)) {
    return "The certificate is not usable: " + (($chain.ChainStatus | ForEach-Object { $_.StatusInformation.Trim() }) -join " ")
  }
  if ($signature.Status -ne "Valid") { return "The signature is not valid: $($signature.StatusMessage)" }
  if (-not $signature.TimeStamperCertificate) { return "The signature has no timestamp." }
}

$started = [datetime]::MinValue
if (-not $CheckOnly) {
  Set-Location C:\CodeSignTool
  $u = Read-Host "SSL.com username"
  $p = Read-Host "SSL.com password" -AsSecureString
  $t = Read-Host "eSigner TOTP secret" -AsSecureString
  New-Item -ItemType Directory -Force $out | Out-Null

  Write-Host "Signing..." -ForegroundColor Cyan
  $started = Get-Date
  & .\CodeSignTool.bat sign `
    -username="$u" `
    -password="$([Net.NetworkCredential]::new('', $p).Password)" `
    -totp_secret="$([Net.NetworkCredential]::new('', $t).Password)" `
    -input_file_path="$nsis\$name" `
    -output_dir_path="$out"
  Remove-Variable u, p, t -ErrorAction SilentlyContinue
  Write-Host ""
}

$problem = Get-SigningProblem $signed $started
if ($problem) {
  Write-Host "NOT SIGNED. $problem" -ForegroundColor Red
} else {
  Write-Host "Done. The signature was checked and is good: $signed" -ForegroundColor Green
}

if (-not $CheckOnly) {
  Write-Host ""
  Write-Host "Press Enter to close..."
  Read-Host | Out-Null
}
exit $(if ($problem) { 1 } else { 0 })
