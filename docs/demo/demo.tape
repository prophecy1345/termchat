Output demo.gif
Set Shell "bash"
Set Theme { "name": "Catppuccin Mocha Mantle", "background": "#181825", "foreground": "#cdd6f4" }
Set Width 1200
Set Height 700
Set FontSize 18
Set Padding 12
Set Framerate 10
Set TypingSpeed 100ms

Hide
Type@1ms 'exec tmux -2 -S "$HOME/socket" attach'
Enter
Sleep 1s
Show

Sleep 1s
Type "deploy is green?"
Sleep 400ms
Enter
Sleep 2s
Ctrl+B
Type "o"
Type "yes, ship it"
Sleep 400ms
Enter
Sleep 2s

Ctrl+F
Ctrl+B
Type "o"
Ctrl+F
Sleep 4s
Escape
Ctrl+B
Type "o"
Escape
Sleep 700ms

Ctrl+Q
Sleep 2s
Type@80ms 'termchat ask alice "deploy to prod?" && echo yes'
Sleep 600ms
Enter
Sleep 3s
Ctrl+B
Type "o"
Type "yes "
Ctrl+B
Type "y"
Sleep 800ms
Enter
Sleep 3s
