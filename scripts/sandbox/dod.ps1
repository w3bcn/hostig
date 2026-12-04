<#
.SYNOPSIS
  Prueba de la definición de hecho de la fase 1 (docs/ARCHITECTURE.md) en Windows.

.DESCRIPTION
  Compatible con Windows PowerShell 5.1 (el de Windows Sandbox). Pensada para Windows Sandbox (máquina limpia, sin el redistribuible de Visual C++),
  lanzada por hostig-dod.wsb. También corre en el CI de Windows con -Ci, donde la
  máquina no está limpia: allí valida el guion y el producto, no el punto 6.

  Ejecuta, sobre una carpeta de datos vacía:
    1. hostig start: descarga, verifica, arranca y responde con el health check.
    2. hostig stop: vuelca, apaga MariaDB con su comando, puertos libres, procesos fuera,
       línea de apagado en el log.
    3. Con el puerto HTTP ocupado, start no lanza nada, nombra al ocupante y propone otro.
    4. Cerrar la ventana deja los servidores en marcha; stop desde la CLI los apaga.
    5. Ni PATH cambiado ni escrituras fuera de la carpeta de datos (lista para revisar).
    6. Sin redistribuible de VC++ en el sistema, los binarios arrancan desde el runtime.

  Deja un informe en <kit>\resultados\.
#>
[CmdletBinding()]
param(
    # Carpeta con hostig.exe, hostig-supervisor.exe y hostig-desktop.exe.
    [string]$Kit = $PSScriptRoot,
    # Modo CI: la máquina no está limpia y no hay escritorio garantizado.
    [switch]$Ci
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 3

$stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
$resultDir = Join-Path $Kit "resultados\$stamp"
New-Item -ItemType Directory -Force -Path $resultDir | Out-Null
$transcript = Join-Path $resultDir 'consola.txt'
Start-Transcript -Path $transcript | Out-Null

$results = [System.Collections.Generic.List[object]]::new()
function Add-Result([string]$Id, [string]$Name, [string]$Outcome, [string]$Detail) {
    # Outcome: OK, FALLO, REVISAR (necesita ojo humano), NO-APLICA
    $results.Add([pscustomobject]@{ id = $Id; nombre = $Name; resultado = $Outcome; detalle = $Detail })
    $color = switch ($Outcome) { 'OK' { 'Green' } 'FALLO' { 'Red' } default { 'Yellow' } }
    Write-Host ("[{0}] {1} {2}: {3}" -f $Outcome, $Id, $Name, $Detail) -ForegroundColor $color
}

$hostig = Join-Path $Kit 'hostig.exe'
$desktop = Join-Path $Kit 'hostig-desktop.exe'
foreach ($bin in @($hostig, (Join-Path $Kit 'hostig-supervisor.exe'))) {
    if (-not (Test-Path $bin)) { throw "falta $bin en el kit" }
}

# Carpeta de datos vacía, fuera del kit para no mezclarla con los binarios.
$data = Join-Path $env:LOCALAPPDATA "HostigDoD\$stamp"
New-Item -ItemType Directory -Force -Path $data | Out-Null
$env:HOSTIG_DATA_DIR = $data
Write-Host "Carpeta de datos: $data"

function Invoke-Hostig([string[]]$HostigArgs, [int]$TimeoutSec = 900) {
    $out = Join-Path $resultDir ("cli-{0}.out" -f ([guid]::NewGuid().ToString('N').Substring(0, 8)))
    $err = "$out.err"
    $p = Start-Process -FilePath $hostig -ArgumentList $HostigArgs -NoNewWindow -PassThru `
        -RedirectStandardOutput $out -RedirectStandardError $err
    $null = $p.Handle  # sin esto, Windows PowerShell 5.1 puede dejar ExitCode vacío
    if (-not $p.WaitForExit($TimeoutSec * 1000)) {
        try { $p.Kill() } catch { }
        throw "hostig $($HostigArgs -join ' ') no terminó en $TimeoutSec s"
    }
    $p.WaitForExit()
    $stdout = Get-Content -Raw -ErrorAction SilentlyContinue $out
    $stderr = Get-Content -Raw -ErrorAction SilentlyContinue $err
    [pscustomobject]@{
        code   = $p.ExitCode
        stdout = if ($stdout) { $stdout } else { '' }
        stderr = if ($stderr) { $stderr } else { '' }
    }
}

function Get-StackStatus {
    $r = Invoke-Hostig @('status') 60
    if ($r.code -ne 0) { return $null }
    try { return $r.stdout | ConvertFrom-Json } catch { return $null }
}

function Get-ServerProcesses {
    Get-CimInstance Win32_Process |
        Where-Object { $_.Name -in @('httpd.exe', 'php-cgi.exe', 'mariadbd.exe') } |
        Select-Object ProcessId, Name, ExecutablePath
}

# Los hijos (httpd, php-cgi) pueden tardar un momento en desaparecer tras el stop.
function Wait-NoServerProcesses([int]$TimeoutSec = 15) {
    $null = Wait-Until { @(Get-ServerProcesses).Count -eq 0 } $TimeoutSec
    $left = @(Get-ServerProcesses)
    foreach ($p in $left) { Write-Host ("  sigue vivo: {0} pid={1} {2}" -f $p.Name, $p.ProcessId, $p.ExecutablePath) }
    return $left
}

function Test-PortListening([int]$Port) {
    [bool](Get-NetTCPConnection -State Listen -LocalPort $Port -ErrorAction SilentlyContinue)
}

function Wait-Until([scriptblock]$Condition, [int]$TimeoutSec) {
    $deadline = (Get-Date).AddSeconds($TimeoutSec)
    while ((Get-Date) -lt $deadline) {
        if (& $Condition) { return $true }
        Start-Sleep -Milliseconds 500
    }
    return [bool](& $Condition)
}

# --- Estado previo (puntos 5 y 6) -------------------------------------------
$pathMachineBefore = [Environment]::GetEnvironmentVariable('Path', 'Machine')
$pathUserBefore = [Environment]::GetEnvironmentVariable('Path', 'User')
$startTime = Get-Date
$vcRegistry = Test-Path 'HKLM:\SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\x64'
$vcSystem32 = Test-Path (Join-Path $env:WINDIR 'System32\vcruntime140.dll')
$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).
    IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)

$httpPort = 8080
$dbPort = 3306

# --- 1. start ---------------------------------------------------------------
try {
    $t = Get-Date
    $r = Invoke-Hostig @('start', '--http-port', "$httpPort", '--db-port', "$dbPort")
    $secs = [int]((Get-Date) - $t).TotalSeconds
    if ($r.code -ne 0) {
        Add-Result '1' 'hostig start' 'FALLO' "código $($r.code): $($r.stderr.Trim())"
    } else {
        $health = try { Invoke-WebRequest -UseBasicParsing "http://127.0.0.1:$httpPort/__hostig/health" -TimeoutSec 10 } catch { $null }
        $status = Get-StackStatus
        $running = $status -and $status.apache.state -eq 'running' -and $status.php.state -eq 'running' -and $status.mariadb.state -eq 'running'
        $runtimes = Join-Path $data 'runtimes'
        $procs = @(Get-ServerProcesses)
        $outside = @($procs | Where-Object { -not $_.ExecutablePath -or -not $_.ExecutablePath.StartsWith($runtimes, [StringComparison]::OrdinalIgnoreCase) })
        $names = ($procs.Name | Sort-Object -Unique) -join ', '
        if ($health -and $health.StatusCode -eq 200 -and $running -and $procs.Count -ge 3 -and $outside.Count -eq 0) {
            Add-Result '1' 'hostig start' 'OK' "en $secs s; health 200; procesos desde el runtime: $names"
        } else {
            $detail = "health=$($health.StatusCode) estado=$($status | ConvertTo-Json -Compress -Depth 4) fuera_del_runtime=$($outside.ExecutablePath -join ';')"
            Add-Result '1' 'hostig start' 'FALLO' $detail
        }
    }
} catch {
    Add-Result '1' 'hostig start' 'FALLO' $_.Exception.Message
}

# --- 2. stop ----------------------------------------------------------------
# Datos de usuario que volcar: así el punto no depende del esquema `test` que
# crea mariadb-install-db en Windows (en Linux no se crea).
try {
    $client = Get-ChildItem -Path (Join-Path $data 'runtimes\mariadb') -Recurse -Filter mariadb.exe -ErrorAction SilentlyContinue |
        Where-Object { $_.DirectoryName -like '*\bin' } | Select-Object -First 1 -ExpandProperty FullName
    $admin = Get-ChildItem -Path (Join-Path $data 'instances') -Recurse -Filter admin.cnf -ErrorAction SilentlyContinue |
        Select-Object -First 1 -ExpandProperty FullName
    if ($client -and $admin) {
        & $client "--defaults-extra-file=$admin" -e "CREATE DATABASE IF NOT EXISTS hostig_dod; CREATE TABLE IF NOT EXISTS hostig_dod.t (id INT PRIMARY KEY); REPLACE INTO hostig_dod.t VALUES (1);"
    }
} catch { Write-Host "aviso: no se pudieron crear datos de prueba: $($_.Exception.Message)" }
try {
    # El id de la instancia no es fijo (p. ej. mariadb-11.4): se busca el error.log.
    $errorLog = Get-ChildItem -Path (Join-Path $data 'instances') -Recurse -Filter error.log -ErrorAction SilentlyContinue |
        Select-Object -First 1 -ExpandProperty FullName
    if (-not $errorLog) { $errorLog = Join-Path $data 'instances\default\logs\error.log' }
    $logBefore = if (Test-Path $errorLog) { (Get-Item $errorLog).Length } else { 0 }
    $r = Invoke-Hostig @('stop') 300
    $backups = @(Get-ChildItem -Recurse -File -ErrorAction SilentlyContinue (Join-Path $data 'backups'))
    $procs = @(Wait-NoServerProcesses)
    $portsFree = -not (Test-PortListening $httpPort) -and -not (Test-PortListening $dbPort)
    $logTail = ''
    if (Test-Path $errorLog) {
        $fs = [IO.File]::Open($errorLog, 'Open', 'Read', 'ReadWrite')
        try { $null = $fs.Seek($logBefore, 'Begin'); $logTail = [IO.StreamReader]::new($fs).ReadToEnd() } finally { $fs.Dispose() }
    }
    $shutdownLine = $logTail -match '(?i)shutdown complete'
    if (-not $shutdownLine) {
        Write-Host "Log de MariaDB ($errorLog, existe=$(Test-Path $errorLog), desde el byte $logBefore), últimas líneas:"
        if (Test-Path $errorLog) { Get-Content $errorLog -Tail 25 | ForEach-Object { Write-Host "  $_" } }
    }
    if ($r.code -eq 0 -and $backups.Count -ge 1 -and $procs.Count -eq 0 -and $portsFree -and $shutdownLine) {
        Add-Result '2' 'hostig stop' 'OK' "copias: $($backups.Count); procesos fuera; puertos libres; línea de apagado en el log"
    } else {
        Add-Result '2' 'hostig stop' 'FALLO' "código=$($r.code) copias=$($backups.Count) procesos=$($procs.Count) puertos_libres=$portsFree apagado_en_log=$shutdownLine $($r.stderr.Trim())"
    }
} catch {
    Add-Result '2' 'hostig stop' 'FALLO' $_.Exception.Message
}

# --- 3. puerto ocupado ------------------------------------------------------
try {
    $listener = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, $httpPort)
    $listener.Start()
    try {
        $r = Invoke-Hostig @('start', '--http-port', "$httpPort", '--db-port', "$dbPort") 120
        Start-Sleep -Seconds 1
        $procs = @(Get-ServerProcesses)
        $text = "$($r.stdout) $($r.stderr)"
        $namesOccupant = $text -match '(?i)powershell|pwsh' -or $text -match "$PID"
        $suggests = $text -match 'propuesto: 80[89]\d'
        if ($r.code -ne 0 -and $procs.Count -eq 0 -and $namesOccupant -and $suggests) {
            Add-Result '3' 'puerto ocupado' 'OK' "no lanza nada; nombra al ocupante y propone otro puerto"
        } elseif ($r.code -ne 0 -and $procs.Count -eq 0) {
            Add-Result '3' 'puerto ocupado' 'REVISAR' "no lanzó nada, pero revisa el mensaje (ocupante=$namesOccupant, propuesta=$suggests): $($text.Trim())"
        } else {
            Add-Result '3' 'puerto ocupado' 'FALLO' "código=$($r.code) procesos=$($procs.Count): $($text.Trim())"
        }
    } finally {
        $listener.Stop()
    }
} catch {
    Add-Result '3' 'puerto ocupado' 'FALLO' $_.Exception.Message
}

# --- 4. cerrar la ventana no para los servidores -----------------------------
function Invoke-ArrancarEnVentana([System.Diagnostics.Process]$Window) {
    # Pulsa el botón Arrancar por UI Automation (WebView2 expone el árbol accesible).
    Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
    $root = [System.Windows.Automation.AutomationElement]::RootElement
    $byPid = [System.Windows.Automation.PropertyCondition]::new(
        [System.Windows.Automation.AutomationElement]::ProcessIdProperty, $Window.Id)
    $deadline = (Get-Date).AddSeconds(30)
    while ((Get-Date) -lt $deadline) {
        $win = $root.FindFirst([System.Windows.Automation.TreeScope]::Children, $byPid)
        if ($win) {
            $byName = [System.Windows.Automation.PropertyCondition]::new(
                [System.Windows.Automation.AutomationElement]::NameProperty, 'Arrancar')
            $button = $win.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $byName)
            if ($button) {
                $pattern = $button.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern)
                $pattern.Invoke()
                return $true
            }
        }
        Start-Sleep -Milliseconds 500
    }
    return $false
}

try {
    if (-not (Test-Path $desktop)) {
        Add-Result '4' 'cerrar la ventana' 'NO-APLICA' 'falta hostig-desktop.exe en el kit'
    } else {
        $window = Start-Process -FilePath $desktop -PassThru
        $clicked = $false
        try { $clicked = Invoke-ArrancarEnVentana $window } catch { $clicked = $false }
        if (-not $clicked) {
            if ($Ci) {
                Add-Result '4' 'cerrar la ventana' 'NO-APLICA' 'sin escritorio interactivo para pulsar Arrancar'
                try { $window.Kill() } catch { }
                throw [System.OperationCanceledException]::new()
            }
            Write-Host 'No se pudo pulsar Arrancar automáticamente. Púlsalo en la ventana de Hostig; se espera hasta 10 minutos.' -ForegroundColor Yellow
        }
        $upCheck = {
            $s = Get-StackStatus
            if ($s -and ($s.apache.state -eq 'failed' -or $s.php.state -eq 'failed' -or $s.mariadb.state -eq 'failed')) { throw "el arranque desde la ventana falló: $($s | ConvertTo-Json -Compress -Depth 4)" }
            $s -and $s.apache.state -eq 'running' -and $s.mariadb.state -eq 'running'
        }
        $startedCheck = {
            $s = Get-StackStatus
            $s -and ($s.mariadb.state -ne 'stopped' -or $s.apache.state -ne 'stopped')
        }
        # Un clic por UI Automation justo cuando WebView2 termina de cargar a veces
        # no llega a la página: si en 45 s nada ha empezado, se pulsa otra vez.
        if ($clicked) {
            for ($retry = 1; $retry -le 2; $retry++) {
                if (Wait-Until $startedCheck 45) { break }
                Write-Host "El clic en Arrancar no tuvo efecto; reintento $retry."
                try { $null = Invoke-ArrancarEnVentana $window } catch { }
            }
        }
        $up = Wait-Until $upCheck 600
        if (-not $up) {
            Add-Result '4' 'cerrar la ventana' 'FALLO' 'el stack no llegó a arrancar desde la ventana'
        } else {
            $null = $window.CloseMainWindow()
            if (-not $window.WaitForExit(15000)) { $window.Kill() }
            Start-Sleep -Seconds 3
            $s = Get-StackStatus
            $stillUp = $s -and $s.apache.state -eq 'running' -and $s.mariadb.state -eq 'running' -and (Test-PortListening $httpPort)
            $r = Invoke-Hostig @('stop') 300
            Write-Host "stop: código=$($r.code) salida=$($r.stdout.Trim()) $($r.stderr.Trim())"
            $procs = @(Wait-NoServerProcesses)
            if ($procs.Count -gt 0) {
                $supLog = Join-Path $data 'logs\hostig.log'
                Write-Host 'hostig.log, últimas líneas:'
                if (Test-Path $supLog) { Get-Content $supLog -Tail 40 | ForEach-Object { Write-Host "  $_" } }
            }
            if ($stillUp -and $r.code -eq 0 -and $procs.Count -eq 0) {
                Add-Result '4' 'cerrar la ventana' 'OK' 'tras cerrar la ventana seguía en marcha; hostig stop lo paró'
            } else {
                Add-Result '4' 'cerrar la ventana' 'FALLO' "seguía_en_marcha=$stillUp stop=$($r.code) procesos=$($procs.Count)"
            }
        }
    }
} catch [System.OperationCanceledException] {
} catch {
    Add-Result '4' 'cerrar la ventana' 'FALLO' $_.Exception.Message
}

# --- 5. sin PATH ni escrituras fuera de la carpeta de datos ------------------
try {
    $pathSame = ([Environment]::GetEnvironmentVariable('Path', 'Machine') -eq $pathMachineBefore) -and
        ([Environment]::GetEnvironmentVariable('Path', 'User') -eq $pathUserBefore)
    # Ruido del propio Windows (AppRepository, Update, etiquetas de licencia).
    $ignore = @($data, $Kit, $resultDir, $env:TEMP, "$env:LOCALAPPDATA\Microsoft", "$env:LOCALAPPDATA\Packages",
        "$env:ProgramData\Microsoft", "$env:ProgramData\USOPrivate", "$env:ProgramData\USOShared", "$env:ProgramData\regid.1991-06.com.microsoft",
        "$env:APPDATA\Microsoft", "$env:LOCALAPPDATA\ConnectedDevicesPlatform", "$env:USERPROFILE\NTUSER")
    if ($Ci) {
        # Programas preinstalados del runner que se actualizan solos.
        $ignore += @("$env:APPDATA\Mozilla", "${env:ProgramFiles(x86)}\Google", "$env:ProgramFiles\Google", "$env:LOCALAPPDATA\Google")
    }
    $roots = @($env:USERPROFILE, $env:ProgramData, ${env:ProgramFiles}, ${env:ProgramFiles(x86)})
    $written = foreach ($root in $roots) {
        Get-ChildItem -Path $root -Recurse -File -Force -ErrorAction SilentlyContinue |
            Where-Object { $_.LastWriteTime -gt $startTime } |
            Where-Object { $f = $_.FullName; -not ($ignore | Where-Object { $_ -and $f.StartsWith($_, [StringComparison]::OrdinalIgnoreCase) }) } |
            Select-Object -ExpandProperty FullName
    }
    $written = @($written)
    $written | Set-Content -Encoding utf8 (Join-Path $resultDir 'escrituras-fuera-de-datos.txt')
    if ($written.Count -gt 0) {
        Write-Host 'Escrituras fuera de la carpeta de datos (primeras 80):'
        $written | Select-Object -First 80 | ForEach-Object { Write-Host "  $_" }
    }
    $adminNote = if ($isAdmin) { 'la sesión es de administrador (en Sandbox lo es por defecto): no prueba por sí sola que no haga falta' } else { 'sesión sin administrador' }
    if (-not $pathSame) {
        Add-Result '5' 'sin PATH ni escrituras fuera' 'FALLO' 'el PATH cambió'
    } elseif ($written.Count -eq 0) {
        Add-Result '5' 'sin PATH ni escrituras fuera' 'OK' "PATH igual; ninguna escritura fuera de la carpeta de datos; $adminNote"
    } else {
        Add-Result '5' 'sin PATH ni escrituras fuera' 'REVISAR' "PATH igual; $($written.Count) archivos escritos fuera (escrituras-fuera-de-datos.txt), pueden ser del sistema; $adminNote"
    }
} catch {
    Add-Result '5' 'sin PATH ni escrituras fuera' 'FALLO' $_.Exception.Message
}

# --- 6. máquina limpia sin VC++ ---------------------------------------------
if ($Ci) {
    Add-Result '6' 'máquina limpia sin VC++' 'NO-APLICA' 'el runner de CI trae el redistribuible'
} elseif ($vcRegistry -or $vcSystem32) {
    Add-Result '6' 'máquina limpia sin VC++' 'FALLO' "esta máquina tiene el redistribuible (registro=$vcRegistry, System32=$vcSystem32): la prueba no vale, usa Windows Sandbox"
} else {
    $ok1 = $results | Where-Object { $_.id -eq '1' -and $_.resultado -eq 'OK' }
    if ($ok1) {
        Add-Result '6' 'máquina limpia sin VC++' 'OK' 'sin redistribuible en el sistema; httpd, php-cgi y mariadbd arrancaron desde la carpeta del runtime'
    } else {
        Add-Result '6' 'máquina limpia sin VC++' 'FALLO' 'sin redistribuible, pero el punto 1 no pasó'
    }
}

# --- Informe ----------------------------------------------------------------
$logs = @(Join-Path $data 'logs\hostig.log') + @(Get-ChildItem -Path (Join-Path $data 'instances') -Recurse -Filter error.log -ErrorAction SilentlyContinue | Select-Object -ExpandProperty FullName)
foreach ($src in $logs) {
    if ($src -and (Test-Path $src)) { Copy-Item $src (Join-Path $resultDir (Split-Path $src -Leaf)) -ErrorAction SilentlyContinue }
}
$os = Get-CimInstance Win32_OperatingSystem
$lines = @(
    '# Definición de hecho de la fase 1 · informe',
    '',
    "- Fecha: $(Get-Date -Format 'yyyy-MM-dd HH:mm:ss')",
    "- Sistema: $($os.Caption) $($os.Version)",
    "- Modo: $(if ($Ci) { 'CI (máquina no limpia)' } else { 'máquina limpia / Windows Sandbox' })",
    "- VC++ en el sistema: registro=$vcRegistry, System32\vcruntime140.dll=$vcSystem32",
    "- Carpeta de datos: $data",
    '',
    '| Punto | Prueba | Resultado | Detalle |',
    '|---|---|---|---|'
)
foreach ($r in $results) {
    $lines += "| $($r.id) | $($r.nombre) | $($r.resultado) | $(($r.detalle -replace '\|', '/') -replace '\r?\n', ' ') |"
}
$report = Join-Path $resultDir 'informe.md'
$lines | Set-Content -Encoding utf8 $report
$results | ConvertTo-Json -Depth 3 | Set-Content -Encoding utf8 (Join-Path $resultDir 'informe.json')
Write-Host "`nInforme: $report"

# Si algo quedó en marcha, se para (sin dejar servidores sueltos).
if (Get-StackStatus) { $null = Invoke-Hostig @('stop') 300 }
$null = Invoke-Hostig @('supervisor', 'stop') 60
Stop-Transcript | Out-Null

$failed = @($results | Where-Object { $_.resultado -eq 'FALLO' }).Count
exit ([int]($failed -gt 0))
