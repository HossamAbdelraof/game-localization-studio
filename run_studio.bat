@echo off
setlocal
chcp 65001 >nul
cd /d "%~dp0"

if exist "%~dp0dist\game-translation-lab.exe" (
    start "" "%~dp0dist\game-translation-lab.exe"
    exit /b 0
)

where link.exe >nul 2>&1
if errorlevel 1 (
    set "VCVARS="
    set "VSWHERE=%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe"
    if exist "%VSWHERE%" (
        for /f "usebackq tokens=*" %%i in (`"%VSWHERE%" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath`) do (
            if exist "%%i\VC\Auxiliary\Build\vcvars64.bat" set "VCVARS=%%i\VC\Auxiliary\Build\vcvars64.bat"
        )
    )
    if not defined VCVARS (
        for %%R in ("%ProgramFiles%" "%ProgramFiles(x86)%") do (
            for %%V in (18 2022 2019) do (
                for %%E in (Community Professional Enterprise BuildTools) do (
                    if not defined VCVARS if exist "%%~R\Microsoft Visual Studio\%%V\%%E\VC\Auxiliary\Build\vcvars64.bat" (
                        set "VCVARS=%%~R\Microsoft Visual Studio\%%V\%%E\VC\Auxiliary\Build\vcvars64.bat"
                    )
                )
            )
        )
    )
    if not defined VCVARS (
        echo Visual Studio C++ build tools not found ^(vcvars64.bat^).
        pause
        exit /b 1
    )
    call "%VCVARS%" >nul
    if errorlevel 1 (
        echo Failed to initialize Visual Studio environment.
        pause
        exit /b 1
    )
)

echo Building Game Translation Lab ^(release^)...
cargo build --release -p game-translation-lab
if errorlevel 1 (
    echo Build failed.
    pause
    exit /b 1
)

if not exist "%~dp0dist" mkdir "%~dp0dist"
copy /y "%~dp0target\release\game-translation-lab.exe" "%~dp0dist\game-translation-lab.exe" >nul
if errorlevel 1 (
    echo Failed to copy executable to dist\.
    pause
    exit /b 1
)

start "" "%~dp0dist\game-translation-lab.exe"
exit /b 0
