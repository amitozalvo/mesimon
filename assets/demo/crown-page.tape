# The crown's ticket page: a crowned ticket's card is lit with the one
# decision its agent left the person, Enter opens its page, the two workers
# the crown started finish one after the other and each wakes the crown
# (the page's corner counts the news, a bolt lands on the shin, the crown
# answers in a short turn), and the person answers the hand from NEEDS YOU.
# Run through record.sh (`record.sh crown-page`), never alone: seed.py has
# crowned and started "Release 1.0", whose first turn started both workers
# and raised the hand; the workers start their work as the take opens
# (stub-claude.py, `go`).

Output crown-page.gif

Set Shell "bash"
Set FontFamily "JetBrains Mono,JetBrainsMono Nerd Font Mono,Menlo,monospace"
Set FontSize 14
# 126 x 30 cells: a page of 121 columns or more has the wider rail and the
# larger shin, which is the one the bolt lands on here. The other clips
# are 120 wide.
Set Width 1188
Set Height 590
Set Padding 12
Set Framerate 24
Set TypingSpeed 55ms
Set CursorBlink false
Set Theme { "name": "graphite", "background": "#131417", "foreground": "#E9E7E1", "cursor": "#F1EFE9", "selection": "#272B31", "black": "#131417", "red": "#D5809A", "green": "#6FBFB0", "yellow": "#F0A93A", "blue": "#46ACFC", "magenta": "#D182DA", "cyan": "#00BCB9", "white": "#E9E7E1", "brightBlack": "#5E5B55", "brightRed": "#F47A7A", "brightGreen": "#7EB850", "brightYellow": "#BAA601", "brightBlue": "#00B8D8", "brightMagenta": "#9697FF", "brightCyan": "#20C188", "brightWhite": "#F1EFE9" }

Hide
Type 'cd "$DEMO_REPO" && clear && exec python3 "$DEMO_TERM" "$DEMO_MESIMON"'
Enter
# The board is up once a worker the crown started is spinning. The cursor
# goes to the crown's card, two columns right, before the take opens.
Wait+Screen@20s /[⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏] Health/
Type "l"
Sleep 0.3s
Type "l"
Sleep 0.5s
Show

# The board: two workers at work, and the crown's card lit with its question.
Sleep 2s

# Enter on the card is its page: the conversation, NEEDS YOU with the
# crown's hand, its session and notes, and the shin wearing the crown.
Enter

# The first worker finishes. The corner counts its news, the bolt lands on
# the shin and the crown says what it heard. Then the second.
Wait+Screen@30s /One worker is still out/
Wait+Screen@30s /Both wait in REVIEW/
Sleep 1.8s

# Up to the hand under NEEDS YOU: it opens in the conversation with its
# reason. Enter lists its choices, and Enter sends the recommended one.
Type "k"
Sleep 1.5s
Enter
Sleep 2s
Enter

# The hand reads `answered`. Back down to the session: the choice in the
# conversation, and what the crown says to it.
Wait+Screen@20s /answered/
Sleep 1.2s
Type "j"
Wait+Screen@20s /gets its tag/
Sleep 3s
