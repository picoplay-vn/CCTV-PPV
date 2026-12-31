#define AppName "CCTV PPV"
#define AppVersion "0.1.2"
[Setup]
AppId={{5D92582E-D2D0-4FE6-9820-24BBFE0A643D}
AppName={#AppName}
AppVersion={#AppVersion}
DefaultDirName={autopf}\CCTV PPV
DefaultGroupName={#AppName}
OutputDir=output
OutputBaseFilename=CCTV-PPV-Setup
Compression=lzma2
SolidCompression=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=lowest
UninstallDisplayIcon={app}\CCTV-PPV.exe

[Files]
Source: "dist\CCTV-PPV.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "dist\ffmpeg.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "dist\FFmpeg-LICENSE.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "dist\README.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\CCTV PPV"; Filename: "{app}\CCTV-PPV.exe"
Name: "{autodesktop}\CCTV PPV"; Filename: "{app}\CCTV-PPV.exe"; Tasks: desktopicon

[Tasks]
Name: "desktopicon"; Description: "Tạo biểu tượng trên màn hình"; GroupDescription: "Biểu tượng:"

[Run]
Filename: "{app}\CCTV-PPV.exe"; Description: "Mở CCTV PPV"; Flags: nowait postinstall skipifsilent
