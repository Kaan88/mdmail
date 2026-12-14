Servo mail viewer (mdmail Servo reader spike)

A test build, not mdmail. It shows mails the way mdmail's reader would hand them to the Servo
engine, one at a time, so Servo's rendering can be judged by eye next to mdmail's own reader.

Run servo-mail-viewer.exe. It opens the mails in the "mails" folder next to it (public sample
newsletters and receipts, and mdmail's own test mails). To try your own, save some mails as .eml
files into that folder, or start it with a folder:  servo-mail-viewer.exe C:\path\to\mails

Keys
  Left / Right   previous / next mail
  D              dark or light (dark runs mdmail's own dark-mode script)
  I              remote pictures on or off (off at the start, as in mdmail)
  A              the table-centring fix on or off (Servo 0.9 does not centre tables inside
                 <td align=center>; off shows how it draws without the fix)
  Mouse wheel    scroll

The window title shows the mail, the mode, how many remote requests were blocked and how long
Servo took to load it. Links do not open. It writes temporary pages to the temp folder and
removes them when closed. It does not touch mdmail or its data.

servo-reader-spike.exe is the measuring tool from the spike: it renders a folder of .html bodies
to PNG files and prints timings and memory.
