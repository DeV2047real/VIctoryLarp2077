# Dot-sourced by the build scripts: keeps this PC's user folder (and so the Windows account's name) out of what
# they build. The compiler writes the source paths of every package into a program, and those are below it.

# Runs $Build with the user folder written as ~ in the built program.
function Invoke-PrivateBuild([scriptblock]$Build) {
    $before = $env:CARGO_ENCODED_RUSTFLAGS
    # Encoded: the folder's name may have spaces, on which RUSTFLAGS is split.
    $flags = @(if ($before) { $before -split [char]31 } elseif ($env:RUSTFLAGS) { $env:RUSTFLAGS -split '\s+' })
    foreach ($folder in @($env:USERPROFILE, $env:CARGO_HOME) | Where-Object { $_ } | Select-Object -Unique) {
        $flags += "--remap-path-prefix=$folder=~"
    }
    $env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]31
    try { & $Build } finally { $env:CARGO_ENCODED_RUSTFLAGS = $before }
}

# Throws when $Path has the user folder's name in it, as UTF-8 or UTF-16.
function Assert-NoUserFolder([string]$Path) {
    $name = Split-Path -Leaf $env:USERPROFILE
    $latin = [Text.Encoding]::GetEncoding(28591)
    $text = $latin.GetString([IO.File]::ReadAllBytes($Path))
    foreach ($encoding in [Text.Encoding]::UTF8, [Text.Encoding]::Unicode) {
        # In a path only: a short name could stand anywhere.
        foreach ($slash in '\', '/') {
            $needle = $latin.GetString($encoding.GetBytes("Users$slash$name"))
            if ($text.IndexOf($needle, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
                throw "$Path has this PC's user folder in it"
            }
        }
    }
    Write-Host "No user folder in $Path"
}
