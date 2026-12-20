# The tiers still: Settings › Agents › Tiers, with the three tiers seed.py
# saved (`TIERS`), each an agent, a model, an effort and the person's words
# on when to use it. The picture is this tape's Screenshot; its Output is a
# clip nobody keeps. Run through record.sh (`record.sh tiers`), never alone.

Output ../../target/tiers-take.gif

Set Shell "bash"
Set FontFamily "JetBrains Mono,JetBrainsMono Nerd Font Mono,Menlo,monospace"
Set FontSize 14
# 120 x 30 cells, the width the board's goldens are drawn at.
Set Width 1132
Set Height 590
Set Padding 12
Set Framerate 24
Set TypingSpeed 55ms
Set CursorBlink false
Set Theme { "name": "graphite", "background": "#131417", "foreground": "#E9E7E1", "cursor": "#F1EFE9", "selection": "#272B31", "black": "#131417", "red": "#D5809A", "green": "#6FBFB0", "yellow": "#F0A93A", "blue": "#46ACFC", "magenta": "#D182DA", "cyan": "#00BCB9", "white": "#E9E7E1", "brightBlack": "#5E5B55", "brightRed": "#F47A7A", "brightGreen": "#7EB850", "brightYellow": "#BAA601", "brightBlue": "#00B8D8", "brightMagenta": "#9697FF", "brightCyan": "#20C188", "brightWhite": "#F1EFE9" }

Hide
Type 'cd "$DEMO_REPO" && clear && exec python3 "$DEMO_TERM" "$DEMO_MESIMON"'
Enter
# The board is up once the agent seed.py started is spinning.
Wait+Screen@20s /[⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏] Rate/
Show
Sleep 1s

# `,` opens Settings; four rows down is Agents, and Tiers is its second row.
Type ","
Sleep 0.8s
Type "jjjj"
Sleep 0.6s
Enter
Sleep 0.6s
Type "j"
Sleep 0.6s
Enter
Wait+Screen@5s /TIERS/
Sleep 1s
Screenshot tiers.png
Sleep 0.5s
