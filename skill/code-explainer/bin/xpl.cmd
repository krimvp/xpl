@echo off
rem Launcher for the xpl CLI on Windows (cmd and PowerShell), in a source checkout.
rem
rem `xpl skill install` replaces this file with one that runs the xpl binary it was installed from. This copy
rem runs where the skill is used from the repository: XPL_CLI when set, else the binary that `npm run build`
rem makes. It runs the CLI with the same arguments and exit code. bin/xpl is the same launcher for sh.
setlocal
set "cli=%XPL_CLI%"
if not defined cli set "cli=%~dp0..\..\..\rust\target\release\xpl.exe"
if not exist "%cli%" echo xpl: the CLI is unavailable: "%cli%" does not exist. Set XPL_CLI, or build it once from the repository root: npm install, then npm run build.>&2
if not exist "%cli%" exit /b 1
"%cli%" %*
