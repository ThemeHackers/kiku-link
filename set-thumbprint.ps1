<#
.SYNOPSIS
    Prepares Authenticode signing for this session: finds (or creates) a
    code-signing certificate and sets the signing environment variables.

.DESCRIPTION
    Creates a self-signed certificate with the CodeSigning key usage (the
    plain New-SelfSignedCertificate default is server/client auth, which
    signtool rejects) when none with the code-signing EKU exists yet, then
    sets KIKULINK_SIGN_THUMBPRINT and KIKULINK_SIGN_TIMESTAMP_URL for this
    PowerShell session only. Persist them in .env (see .env.example) if
    they should survive new shells.

    A self-signed certificate is for local smoke tests only: the release
    build requires signatures its verification reports as Valid (true
    only where this cert is trusted), and on end-user machines the
    service set-up tool refuses files whose signature chain it cannot
    validate. Shipped releases need a CA-issued code-signing certificate
    (or Azure Trusted Signing) with the same thumbprint env vars.
#>
$cert = Get-ChildItem Cert:\CurrentUser\My |
    Where-Object {
        $_.Subject -match 'KikuLink Code Signing' -and
        $_.EnhancedKeyUsageList.ObjectId -contains '1.3.6.1.5.5.7.3.3' -and
        $_.HasPrivateKey
    } |
    Sort-Object NotAfter -Descending |
    Select-Object -First 1
if (-not $cert) {
    $cert = New-SelfSignedCertificate -Type CodeSigning -Subject 'CN=KikuLink Code Signing' `
        -KeyUsage DigitalSignature -CertStoreLocation 'Cert:\CurrentUser\My' -NotAfter (Get-Date).AddYears(10)
    Write-Host "Created code-signing certificate $($cert.Thumbprint) (expires $($cert.NotAfter.ToString('yyyy-MM-dd')))."
}
$env:KIKULINK_SIGN_THUMBPRINT = $cert.Thumbprint
if (-not $env:KIKULINK_SIGN_TIMESTAMP_URL) {
    $env:KIKULINK_SIGN_TIMESTAMP_URL = 'http://timestamp.digicert.com'
}
Write-Host "KIKULINK_SIGN_THUMBPRINT=$($cert.Thumbprint)"
Write-Host "KIKULINK_SIGN_TIMESTAMP_URL=$env:KIKULINK_SIGN_TIMESTAMP_URL"
Write-Warning 'Self-signed certificate: signatures verify only where this cert is trusted. Do not ship releases signed with it (the service set-up tool refuses them on user machines); use a CA-issued certificate for releases - see .env.example.'
