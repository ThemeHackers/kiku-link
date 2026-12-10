$cert = New-SelfSignedCertificate -Subject 'KikuLink Code Signing' -CertStoreLocation 'Cert:\CurrentUser\My' -NotAfter (Get-Date).AddYears(10)


$thumbprint = $cert.Thumbprint.Replace(' ', '')


Write-Host 'KIKULINK_SIGN_THUMBPRINT = ' $thumbprint


$env:KIKULINK_SIGN_THUMBPRINT = $thumbprint

Write-Host 'Environment variables have been set up.'