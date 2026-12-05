Bathysphere test release
========================

This folder installs Bathysphere for your user. It needs no password.
It does not change your system. Everything goes into your home folder.
Only the optional root helper (step 4) needs your password and changes
the system.

Do these steps in Desktop Mode, in Konsole (or any terminal).


1. Check the download
---------------------

Before you unpack it, check the SHA-256 of the file you downloaded.
We send you the right value separately (by chat or email, not on the
download page). In the folder with the download, run:

    sha256sum bathysphere-*-x86_64.tar.gz

The long number it prints must be exactly the one we sent you.
If it is different, stop and tell us.


2. Unpack and install
---------------------

The download is called bathysphere-<version>-x86_64.tar.gz. In the
commands below, type the version you got in place of <version>: it is
the part of the file name between "bathysphere-" and "-x86_64" (a test
build ends in -dirty):

    tar -xzf bathysphere-<version>-x86_64.tar.gz
    cd bathysphere-<version>-x86_64
    bash install.sh

A test build (built from changes that were not committed) has a file
SOURCE-NOTE in this folder, and install.sh shows its first line before
it installs anything.

Always type "bash install.sh", also if your terminal uses fish.

install.sh first checks every file against PAYLOAD.sha256. Then it writes:

  ~/.local/lib/bathysphere/
      the programs, and a copy of uninstall.sh
  ~/.config/systemd/user/bathysphere-hostd.service
      the Bathysphere service; it starts when you log in
  ~/.local/state/bathysphere/install-manifest.json
      the list of everything it made

If Steam is closed, it also adds "Bathysphere" to your Steam library.
If Steam is open, it tells you the command to run later.
If the shortcut is already there (you install again or update), it
says so.

Options:
  --no-start   do not start the service now (it starts at your next login)
  --no-home    do not add the Bathysphere shortcut to Steam

While it runs, Bathysphere keeps its data in ~/.local/share/bathysphere,
~/.local/state/bathysphere and ~/.cache/bathysphere.


3. Use it
---------

The command line tool is ~/.local/lib/bathysphere/bin/bathys.
To type less, run this once in your terminal:

    alias bathys=~/.local/lib/bathysphere/bin/bathys

Then check your device:

    bathys doctor --profile v1


4. Root actions (optional)
--------------------------

A few plugins have actions that need root, such as turning on network
time. They need Bathysphere's root helper, which you install once, with
your password. In this folder:

    sudo bash install-helper.sh

If your user has no password yet (a new Steam Deck has none), set one
first with: passwd

Then each action asks an administrator in Bathysphere Home, once, to
allow it with their password. To update the helper, run the same command
in the folder of a newer release. To remove it with every approval:

    sudo bash uninstall-helper.sh


5. Uninstall
------------

Close Steam first. Then, in this folder:

    bash uninstall.sh

If you deleted this folder, use the copy that install.sh made:

    bash ~/.local/lib/bathysphere/share/bathysphere/installer/uninstall.sh

It removes everything Bathysphere made, also your plugins and their data.

  --keep-data   keep your plugins, their data and the settings
  --dry-run     only show what it would remove; change nothing

It never removes your reports in ~/bathysphere-reports. It does not
remove the root helper; it tells you when that is still installed.

If Steam is open, Steam does not let uninstall.sh remove the shortcut.
Then uninstall.sh removes everything else, tells you how to remove the
"Bathysphere" shortcut in Steam yourself, and ends with exit code 2.


6. Check that nothing is left
-----------------------------

In this folder:

    bash bathys-verify-clean

It changes nothing. It should end with "Nothing left."
Data you kept with --keep-data is listed under "Kept".
Add --json for a result that programs can read.


Exit codes
----------

You see the exit code of the last command with: echo $?
(in fish: echo $status)

  install.sh           0 installed, 1 failed, 2 wrong options
  uninstall.sh         0 removed, 1 failed or something is left,
                       2 everything is removed except the Steam shortcut,
                       3 wrong options
  bathys-verify-clean  0 nothing left, 1 something is left, 2 wrong options,
                       3 it could not check (the message says why)
  install-helper.sh    0 installed, 1 failed, 2 wrong options
  uninstall-helper.sh  0 removed, 1 failed or something is left,
                       2 wrong options

If something goes wrong, copy the whole message and send it to us.
