@echo off
chcp 65001 >nul
cd /d "%~dp0"
echo Starting Game Localization Studio...
python app.py
pause
