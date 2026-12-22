# Adds or removes the folder in $env:KK_DIR in the PATH of the current user. Run by the installer.
# The value keeps its type and its %VARIABLES% unexpanded, and nothing else in it changes.
$ErrorActionPreference = 'Stop'
$dir = $env:KK_DIR
$key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
try {
    $value = [string]$key.GetValue('Path', '', 'DoNotExpandEnvironmentNames')
    $kind = 'ExpandString'
    if ($value) { $kind = $key.GetValueKind('Path') }
    $parts = @($value -split ';' | Where-Object { $_ -and ($_.TrimEnd('\') -ne $dir.TrimEnd('\')) })
    if ($env:KK_ACT -eq 'add') { $parts += $dir }
    $key.SetValue('Path', ($parts -join ';'), $kind)
} finally {
    $key.Close()
}
