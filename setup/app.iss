; Everything the installer knows about Better Mic. The installer of blood-ui-kit reads it, for Inno Setup and for its
; window, which is why each line is a plain `#define Name "text"`.

#define AppName "Better Mic"
#ifndef AppVersion
  #define AppVersion "1.0.0"
#endif
#ifndef AppIcon
  #define AppIcon "..\app\app.ico"
#endif
#define AppPublisher "NoxLoveYa"
; Never change it: a new one would install beside the old version.
#define AppId "{431F9F37-DC0A-4E69-992B-79857B7484AB}"
#define AppExe "better-mic.exe"

#define AppDir "{localappdata}\Programs\Better Mic"
; The presets and the settings. Better Mic before 1.0 kept its presets there too.
#define DataDir "{userappdata}\dev.bettermic.app"

#define QuitArgument "--quit"

#define Switch1 "desktopicon | off | Desktop shortcut"
#define Switch2 ""

#define WaitText "Better Mic is closing. Other apps don't hear you until it runs again."
#define DoneText "You'll find it in the Start menu. It walks you through the rest."
#define KeepText "Your presets and settings stay, for when you install it again."
#define DeleteText "Your presets and settings are deleted, also those from before version 1.0. This can't be undone."