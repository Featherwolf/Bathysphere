<!-- SPDX-License-Identifier: GPL-2.0-or-later -->
<!-- Generated from crates/bathys-proto/consent-lines.json by crates/bathys-proto/tests/tables.rs; do not edit. -->
# What Bathysphere asks you to allow

Every line Bathysphere shows when it asks you to allow something, and what it means. A word in braces, such as
`{hosts}`, stands for what the line names: servers, files, programs or titles.

<a id="source.local"></a>

## From a file, not from the catalog. Fingerprint: {sha256}

**What it allows:** Lets you install a plugin from a file; the catalog has not built or reviewed it. The fingerprint identifies the exact file.

**Why a plugin might need it:** For example, a plugin you made yourself, or one that is not in the catalog yet.

**What Bathysphere still prevents:** It runs with the same limits as any plugin and gets only what you allow here.

<a id="source.replaces"></a>

## Replaces the copy you installed from {source}

**What it allows:** Lets this copy replace the plugin you have, which came from another source: the catalog or a file.

**Why a plugin might need it:** For example, to try the author's test version in place of the catalog's, or to switch back.

**What Bathysphere still prevents:** It starts fresh, without the old copy's data, approvals or hardware rules, unless you choose to keep them.

<a id="keep.data"></a>

## Keep this plugin's data, approvals and hardware rules

**What it allows:** Lets the new copy keep the old copy's saved data, its approvals for web pages and admin actions, the hardware changes you confirmed and its hardware rules.

**Why a plugin might need it:** For example, when you switch to the author's test version and want your notes and settings to stay.

**What Bathysphere still prevents:** Left off, the new copy starts fresh and can't read anything the old copy saved.

<a id="fork.catalog"></a>

## Based on the Decky plugin {repo}

**What it allows:** Lets you see which Decky plugin this one was adapted from, so its original authors keep their credit.

**Why a plugin might need it:** For example, a Decky plugin adapted to run on Bathysphere with as few changes as possible.

**What Bathysphere still prevents:** It was built by the catalog from public source and reviewed, and it gets only what you allow here.

<a id="fork.local"></a>

## Says it is based on {repo} (not checked)

**What it allows:** Lets you see which Decky plugin a file says it was adapted from. Nobody has checked that claim.

**Why a plugin might need it:** For example, a test build of a Decky plugin adapted to Bathysphere.

**What Bathysphere still prevents:** It still gets only what you allow here, whatever plugin it claims to be.

<a id="prompt.can"></a>

## {plugin} can:

**What it allows:** Introduces what the plugin named may do once you allow it, one thing on each line below.

**Why a plugin might need it:** For example, a notes plugin that saves your notes and syncs them online shows a line for each.

**What Bathysphere still prevents:** It gets only what the lines below say, and it must ask you again before it gets more.

<a id="starts.events"></a>

## Start by itself when: {events}

**What it allows:** Lets the plugin start by itself when the listed things happen, even if you haven't opened it.

**Why a plugin might need it:** For example, to apply a game's settings when that game starts.

**What Bathysphere still prevents:** It gets no extra access this way: the same limits apply as when you open it.

<a id="background"></a>

## Run in the background whenever Game Mode starts

**What it allows:** Lets the plugin start with Game Mode and keep running, even when you don't open it.

**Why a plugin might need it:** For example, to keep a schedule or watch for something while you play.

**What Bathysphere still prevents:** It runs with the same limits as when you open it, including a cap on memory and processor use.

<a id="backend"></a>

## Run a background program on this device

**What it allows:** Lets the plugin run a program of its own behind its screens, as Decky plugins do. It starts and stops with the plugin.

**Why a plugin might need it:** For example, Decky plugins often do their main work in such a program.

**What Bathysphere still prevents:** It runs walled off: it sees only its own folders and files you allow, never runs as admin, and reaches only servers you allow.

<a id="programs"></a>

## Start these programs, with no more access than itself: {programs}

**What it allows:** Lets the plugin's program start the programs listed, either already on your device or included in the plugin.

**Why a plugin might need it:** For example, to convert a video or audio file with a tool made for that.

**What Bathysphere still prevents:** Whatever it starts runs with its own limits, as you, never as admin.

<a id="storage"></a>

## Save its own settings and data

**What it allows:** Lets the plugin save a small amount of its own data on this device.

**Why a plugin might need it:** For example, to remember your choices or notes between sessions.

**What Bathysphere still prevents:** It can't see other plugins' data, and it can keep at most 1 MB.

<a id="secrets"></a>

## Save passwords and keys, encrypted on this device

**What it allows:** Lets the plugin keep passwords or sign-in keys, stored encrypted on this device.

**Why a plugin might need it:** For example, to sign in to an online service for you.

**What Bathysphere still prevents:** Bathysphere keeps them from other plugins and never writes them to its logs.

<a id="files.plugin"></a>

## Read and write files in its own folder

**What it allows:** Lets the plugin keep files in a folder of its own.

**Why a plugin might need it:** For example, to save downloads, pictures or backups it makes.

**What Bathysphere still prevents:** It can't see any other folder, and it can store at most 50 MB.

<a id="network"></a>

## Connect to these servers: {hosts}

**What it allows:** Lets the plugin send data to and get data from the servers listed.

**Why a plugin might need it:** For example, to look up game information or sync with an online account.

**What Bathysphere still prevents:** It can reach only servers you allow, only over secure connections, and never devices on your home network.

<a id="network.when"></a>

## Connect only while “{setting}” is on: {hosts}

**What it allows:** Lets the plugin reach these servers, but only while you have the named setting turned on.

**Why a plugin might need it:** For example, an online sync that you can switch off in its settings.

**What Bathysphere still prevents:** Bathysphere blocks all contact with these servers, pictures included, while the setting is off.

<a id="media"></a>

## Connect to these servers and show their pictures: {hosts}

**What it allows:** Lets the plugin show pictures from the servers listed, and exchange other data with them too.

**Why a plugin might need it:** For example, to show cover art or screenshots from a game database.

**What Bathysphere still prevents:** Bathysphere downloads each picture itself and redraws it, removing hidden data, before anything shows it.

<a id="media.group"></a>

## Show pictures and videos from {group}: {hosts}

**What it allows:** Lets the plugin show pictures and videos from a group of servers Bathysphere maintains, such as Steam's.

**Why a plugin might need it:** For example, to show game artwork and trailers from Steam's servers.

**What Bathysphere still prevents:** It can't fetch other data from these servers, and only Bathysphere updates can change the group.

<a id="media.when"></a>

## Load pictures only while “{setting}” is on: {hosts}

**What it allows:** Lets the plugin show pictures from these servers, but only while you have the named setting on.

**Why a plugin might need it:** For example, cover art from an online service that you can switch off.

**What Bathysphere still prevents:** Bathysphere loads no pictures from them while the setting is off, not even ones it saved earlier.

<a id="notifications"></a>

## Show notifications

**What it allows:** Lets the plugin show short pop-up messages.

**Why a plugin might need it:** For example, to tell you a download has finished.

**What Bathysphere still prevents:** Bathysphere shows the plugin's name and icon on each one and allows at most 10 a minute.

<a id="clipboard.write"></a>

## Copy text when you press its buttons

**What it allows:** Lets the plugin copy text to the clipboard right after you press one of its buttons.

**Why a plugin might need it:** For example, a Copy button for a code or a web address.

**What Bathysphere still prevents:** It can't copy without your press, and it can't see what the clipboard holds.

<a id="ui.openUrl"></a>

## Offer to open web pages, which you confirm

**What it allows:** Lets the plugin offer to open a web page after you press one of its buttons.

**Why a plugin might need it:** For example, a link to its help page or to a sign-in page.

**What Bathysphere still prevents:** Bathysphere shows you the full address first, and nothing opens until you press the button to open it.

<a id="display.looks"></a>

## Apply its own color filters to the screen

**What it allows:** Lets the plugin tint the whole screen with color filters it comes with.

**Why a plugin might need it:** For example, warmer colors at night or a mode for color blindness.

**What Bathysphere still prevents:** Bathysphere removes the filter while its own screens and prompts show, when you turn the plugin off, and at restart.

<a id="steam.apps.read"></a>

## See your Steam library and the game you play

**What it allows:** Lets the plugin see your Steam games, also those you hid and those Steam Family shares with you, which are installed, when you got each, your play time, and the game running now.

**Why a plugin might need it:** For example, to show tips or settings for the game you are playing.

**What Bathysphere still prevents:** It can't change your library, and it sees your non-Steam games' programs and options only if you allow that separately.

<a id="steam.apps.launch"></a>

## Start games when you press its buttons

**What it allows:** Lets the plugin start a Steam game right after you press one of its buttons.

**Why a plugin might need it:** For example, a launcher that sorts your games into your own lists.

**What Bathysphere still prevents:** It can't start games on its own or start non-Steam games, and it starts at most one every 30 seconds.

<a id="steam.user.read"></a>

## See your Steam account name and ID

**What it allows:** Lets the plugin see your Steam profile name and your account ID.

**Why a plugin might need it:** For example, to show your public Steam profile or greet you by name.

**What Bathysphere still prevents:** It can't see your sign-in name or password.

<a id="steam.artwork"></a>

## Change artwork in your Steam library

**What it allows:** Lets the plugin replace the cover, banner, logo or icon of games in your library.

**Why a plugin might need it:** For example, custom artwork in a style you like.

**What Bathysphere still prevents:** Bathysphere saves the original first, so it can be restored, and redraws every picture before using it.

<a id="steam.storage"></a>

## Clear Steam's shader cache and game data, which you confirm

**What it allows:** Lets the plugin see how much shader cache and Proton data each game has, and ask to delete it for the games you choose.

**Why a plugin might need it:** For example, to free space on your device.

**What Bathysphere still prevents:** Bathysphere asks you every time, naming the games and sizes, and warns when Proton data may hold saves; it never deletes anything else.

<a id="steam.movies"></a>

## Change Steam's startup and suspend animations

**What it allows:** Lets the plugin replace the videos Steam plays when it starts and when your device goes to sleep.

**Why a plugin might need it:** For example, animations you download from a community site.

**What Bathysphere still prevents:** Bathysphere saves your own videos first, so they can be restored, and changes nothing else of Steam's.

<a id="system.bluetooth"></a>

## Turn Bluetooth on or off and connect your paired devices

**What it allows:** Lets the plugin see your paired Bluetooth devices with their names and battery levels, turn Bluetooth on or off, and connect or disconnect a paired device.

**Why a plugin might need it:** For example, to connect a controller or headphones from Quick Access.

**What Bathysphere still prevents:** It cannot pair new devices, look for devices nearby, or forget, rename or trust a device.

<a id="steam.home"></a>

## Suggest a game on Steam's home screen

**What it allows:** Lets the plugin put one game of your library first in the recent games on Steam's home screen, with a short line under it that says why.

**Why a plugin might need it:** For example, a game you own but have not played, like one you play now.

**What Bathysphere still prevents:** Steam draws the game as it draws the others, with its own buttons; the plugin can't add games you don't own or change anything else on the home screen.

<a id="steam.shim"></a>

## Use some of Steam's own functions

**What it allows:** Lets the plugin get information from Steam, through Steam functions Bathysphere has reviewed one by one.

**Why a plugin might need it:** For example, to read details that Steam shows on a game's page.

**What Bathysphere still prevents:** It can't change anything in Steam without a separate permission, and it never sees sign-in details, messages or payments.

<a id="steam.apps.launchOptions"></a>

## Read all your games' launch options (may hold passwords)

**What it allows:** Lets the plugin read the launch options of every Steam game, where some people keep passwords or addresses.

**Why a plugin might need it:** For example, to see a game's current options before changing its own.

**What Bathysphere still prevents:** It can change only the launch options it lists, never for non-Steam games or while that game is running.

<a id="launch.vars"></a>

## Set these launch options: {vars}

**What it allows:** Lets the plugin set the listed launch options for your Steam games, to values that fit the patterns shown.

**Why a plugin might need it:** For example, to turn on a graphics option a game supports, such as upscaling.

**What Bathysphere still prevents:** Bathysphere allows only options on its reviewed list, with short plain values it checks.

<a id="launch.args"></a>

## Add these launch options: {args}

**What it allows:** Lets the plugin add or remove the listed options in how your Steam games start.

**Why a plugin might need it:** For example, to make a game start with DirectX 12.

**What Bathysphere still prevents:** It can use only these exact options, never for non-Steam games or while that game is running.

<a id="steam.gamefiles.read"></a>

## Read the files of your installed games

**What it allows:** Lets the plugin read files in your games' folders and in the folders Proton keeps for them.

**Why a plugin might need it:** For example, to check a game's version or whether a mod is installed.

**What Bathysphere still prevents:** It can't change any file, or read the Windows user folders and settings in Proton's folders.

<a id="steam.shortcuts.read"></a>

## See the programs and options of your non-Steam games

**What it allows:** Lets the plugin see your non-Steam games, each with its program, folder and launch options.

**Why a plugin might need it:** For example, to manage emulators or other launchers you added to Steam.

**What Bathysphere still prevents:** It can only look: it can't add, change or start your non-Steam games.

<a id="steam.writes"></a>

## Make these changes in Steam: {changes}

**What it allows:** Lets the plugin make the listed changes in Steam, each one reviewed by Bathysphere.

**Why a plugin might need it:** For example, to change a Steam setting from the plugin's own screen.

**What Bathysphere still prevents:** It can make them only while you have it open or press its buttons, and nothing about your account or sign-in.

<a id="steam.writes.background"></a>

## Make these changes in Steam while its panel is closed: {changes}

**What it allows:** Lets the plugin make the listed changes in Steam at any time, even when you aren't using it.

**Why a plugin might need it:** For example, to undo a Steam setting it changed once a game ends.

**What Bathysphere still prevents:** It can make only these reviewed changes, and nothing about your account or sign-in.

<a id="routes"></a>

## Add these pages to Steam: {pages}

**What it allows:** Lets the plugin add full pages of its own inside Steam.

**Why a plugin might need it:** For example, a page with more room than its Quick Access panel.

**What Bathysphere still prevents:** It can't hide the bar with its name that Bathysphere puts on each page, or change Steam's own pages.

<a id="system.info"></a>

## See your device model, system and battery level

**What it allows:** Lets the plugin see your device model, system version, battery and charger state and power controls, and know when the device goes to sleep, wakes up or Steam shuts down.

**Why a plugin might need it:** For example, to offer settings that suit your device.

**What Bathysphere still prevents:** It never sees serial numbers or an ID that stays the same when the device restarts.

<a id="system.sensors"></a>

## Read temperatures, fan speed and power use

**What it allows:** Lets the plugin read temperatures, fan speed, graphics load and the battery's power use.

**Why a plugin might need it:** For example, to show how hot and busy the device runs during a game.

**What Bathysphere still prevents:** It reads only values any program on the device may read, and it can't change anything.

<a id="fs.home.read"></a>

## Read these files in your home folder: {paths}

**What it allows:** Lets the plugin read the listed files in your home folder.

**Why a plugin might need it:** For example, to check the settings file of another app it works with.

**What Bathysphere still prevents:** It can't change them or read other files, and Bathysphere refuses places that usually hold passwords or browser data.

<a id="fs.system.read"></a>

## Read these system files: {paths}

**What it allows:** Lets the plugin read the listed system files.

**Why a plugin might need it:** For example, to check whether a driver or tool is set up.

**What Bathysphere still prevents:** It reads only these files, only if every user may read them, and it can't change them.

<a id="session.env.read"></a>

## Read these system variables: {names}

**What it allows:** Lets the plugin read the listed system variables, values your session and Steam give to programs.

**Why a plugin might need it:** For example, to check which graphics driver option is turned on.

**What Bathysphere still prevents:** It reads only these names, and Bathysphere refuses names that usually hold passwords or keys.

<a id="systemd.user.read"></a>

## See whether these services run: {units}

**What it allows:** Lets the plugin check whether the listed services of your account are installed and running.

**Why a plugin might need it:** For example, to check that a tool it works with is running.

**What Bathysphere still prevents:** It can only look at these services: it can't start, stop or change them.

<a id="system.performance"></a>

## Change power and speed settings

**What it allows:** Lets the plugin change how much power your device may use and how fast it runs, within the limits shown.

**Why a plugin might need it:** For example, to save battery in light games or speed up demanding ones.

**What Bathysphere still prevents:** It can't go beyond your device's limits, and changes settings only while its screen is open or by rules you allow.

<a id="system.power.advanced"></a>

## Change advanced CPU and GPU power settings

**What it allows:** Lets the plugin fine-tune the processor and graphics chip, such as their speed limits and power balance.

**Why a plugin might need it:** For example, to make a game run cooler or quieter.

**What Bathysphere still prevents:** It works only with a hardware support package you installed, and stays within your device's limits.

<a id="system.battery"></a>

## Change how the battery charges

**What it allows:** Lets the plugin set where charging stops, or pause charging while the device is on.

**Why a plugin might need it:** For example, to keep the battery healthy when you mostly play plugged in.

**What Bathysphere still prevents:** Bathysphere asks you before the first limit below 80% or the first pause, and the plugin can't force the battery to drain.

<a id="system.fan"></a>

## Change the fan mode

**What it allows:** Lets the plugin switch the fan between the modes your device offers, such as quiet or full speed.

**Why a plugin might need it:** For example, a quieter fan while you watch videos.

**What Bathysphere still prevents:** Bathysphere asks you before the first change, and the plugin can never switch the fan off.

<a id="system.profiles"></a>

## Switch power settings by itself (games, charger, battery)

**What it allows:** Lets the plugin set rules that change power settings by themselves, such as when a game starts or you unplug.

**Why a plugin might need it:** For example, a battery-saving setup that turns on whenever you unplug.

**What Bathysphere still prevents:** Its rules can use only settings you allow here, within the same limits, and never Steam's own power settings.

<a id="hw.tdp"></a>

## Set the power limit: {min} to {max} W

**What it allows:** Lets the plugin set your device's power limit anywhere in the range shown.

**Why a plugin might need it:** For example, a lower limit to make the battery last longer.

**What Bathysphere still prevents:** It can't go outside this range, and it changes the limit only while its screen is open.

<a id="hw.gpu.level"></a>

## Set the GPU level: {levels}

**What it allows:** Lets the plugin choose how the graphics chip (GPU) picks its speed, from the levels shown.

**Why a plugin might need it:** For example, a fixed level for steadier frame rates.

**What Bathysphere still prevents:** It can pick only these levels, and only while its screen is open.

<a id="hw.gpu.clock"></a>

## Set the GPU speed: {min} to {max} MHz

**What it allows:** Lets the plugin fix the graphics chip's speed anywhere in the range shown.

**Why a plugin might need it:** For example, a lower speed to save battery in simple games.

**What Bathysphere still prevents:** It can't go outside this range, and it changes the speed only while its screen is open.

<a id="hw.gpu.profile"></a>

## Set the GPU power profile

**What it allows:** Lets the plugin switch the graphics chip between the power profiles your device offers.

**Why a plugin might need it:** For example, a power-saving profile for light games.

**What Bathysphere still prevents:** It can pick only profiles your device offers, and only while its screen is open.

<a id="hw.profile"></a>

## Set the performance profile: {profiles}

**What it allows:** Lets the plugin switch your device between the performance profiles shown.

**Why a plugin might need it:** For example, a quiet profile when you play light games.

**What Bathysphere still prevents:** It can pick only these profiles, and only while its screen is open.

<a id="hw.cpuBoost"></a>

## Turn CPU boost on or off

**What it allows:** Lets the plugin turn the processor's (CPU's) short bursts of extra speed on or off.

**Why a plugin might need it:** For example, turning boost off to save battery and keep the device cooler.

**What Bathysphere still prevents:** It can only switch boost on or off, and only while its screen is open.

<a id="hw.governor"></a>

## Change how the CPU picks its speed

**What it allows:** Lets the plugin choose how the processor picks its speed, from the choices your device offers.

**Why a plugin might need it:** For example, a choice that favors battery life over speed.

**What Bathysphere still prevents:** It can't take this over from another plugin, and the earlier setting returns when it is done or turned off.

<a id="hw.energy"></a>

## Use power-saver or performance mode until it is done

**What it allows:** Lets the plugin put your system in power-saver or performance mode until it is done with it.

**Why a plugin might need it:** For example, performance mode for a demanding game.

**What Bathysphere still prevents:** It only borrows the mode: your usual one returns when it is done, is turned off or Bathysphere stops.

<a id="hw.boost"></a>

## Boost power up to {max} W

**What it allows:** Lets the plugin raise your device's short-term power limit, up to the value shown.

**Why a plugin might need it:** For example, extra speed for the busiest moments of a demanding game.

**What Bathysphere still prevents:** It can't go above this value, and the default returns when it is done or turned off.

<a id="hw.epp"></a>

## Set the CPU energy preference

**What it allows:** Lets the plugin tell the processor whether to favor speed or saving energy.

**Why a plugin might need it:** For example, favoring battery life in light games.

**What Bathysphere still prevents:** It can pick only values your device offers, and the default returns when it is done or turned off.

<a id="hw.cpuLimits"></a>

## Cap CPU speed (down to {min} %); minimum up to {max} % plugged in

**What it allows:** Lets the plugin cap the processor's top speed, and set a lowest speed while plugged in.

**Why a plugin might need it:** For example, a cap that keeps the device cooler and quieter.

**What Bathysphere still prevents:** It stays within the range shown, and the default returns when it is done or turned off.

<a id="hw.socBalance"></a>

## Set the CPU and GPU power balance: {min} to {max}

**What it allows:** Lets the plugin shift power between the processor and the graphics chip, within the range shown.

**Why a plugin might need it:** For example, more power for graphics in games that need it.

**What Bathysphere still prevents:** It stays within this range, and the default returns when it is done or turned off.

<a id="hw.gpuRange"></a>

## Set the GPU speed range: {min} to {max} MHz

**What it allows:** Lets the plugin set the lowest and highest speeds the graphics chip uses, within the range shown.

**Why a plugin might need it:** For example, a lower top speed to save battery.

**What Bathysphere still prevents:** It stays within this range, and the default returns when it is done or turned off.

<a id="hw.packageW"></a>

## Read the CPU's power use

**What it allows:** Lets the plugin read how much power the processor uses, as an average over a second or more.

**Why a plugin might need it:** For example, to show power use next to temperatures.

**What Bathysphere still prevents:** It gets only a rounded average, and it can't change anything.

<a id="hw.chargeLimit"></a>

## Stop charging at {min} % to {max} %

**What it allows:** Lets the plugin choose the battery level where charging stops, within the range shown.

**Why a plugin might need it:** For example, stopping at 80% to reduce battery wear.

**What Bathysphere still prevents:** Bathysphere asks you before the first limit below 80%, and the plugin can't go outside this range.

<a id="hw.chargeBehaviour"></a>

## Pause charging while the device is on

**What it allows:** Lets the plugin stop the battery from charging while the device is on, even on the charger.

**Why a plugin might need it:** For example, to spare the battery during long plugged-in sessions.

**What Bathysphere still prevents:** Bathysphere asks you first, and normal charging returns when the plugin is done or turned off.

<a id="hw.fan.control"></a>

## Switch the fan between SteamOS and the device

**What it allows:** Lets the plugin choose whether SteamOS or the device's own controller runs the fan.

**Why a plugin might need it:** For example, when the device's own fan control is quieter.

**What Bathysphere still prevents:** Bathysphere asks you before the first switch, and either way the fan stays under automatic control.

<a id="hw.fan"></a>

## Set the fan mode: {modes} (back to auto {when})

**What it allows:** Lets the plugin set the fan to the modes shown, such as quiet or full speed.

**Why a plugin might need it:** For example, full speed to keep the device cool in a demanding game.

**What Bathysphere still prevents:** Bathysphere asks you first, the fan returns to automatic in the cases shown, and the plugin can never switch it off.

<a id="hw.none"></a>

## Not available on this device

**What it allows:** Lets you know this device has no such control, so the plugin can't use it here.

**Why a plugin might need it:** For example, the plugin supports several devices, and this one lacks this control.

**What Bathysphere still prevents:** It can't use this control now. If the device gets it later, for example from a hardware support package, the plugin can use it without asking again.

<a id="instructions"></a>

## Show steps you run yourself: {titles}

**What it allows:** Lets the plugin show you steps to follow yourself, such as a command to type in Desktop Mode.

**Why a plugin might need it:** For example, a one-time setup that needs a tool installed.

**What Bathysphere still prevents:** Bathysphere never runs these steps for you, and the plugin can't change them without asking you again.

<a id="instructions.admin"></a>

## Show admin steps you run yourself: {titles}

**What it allows:** Lets the plugin show you steps that need admin rights, for you to run yourself.

**Why a plugin might need it:** For example, installing a system package the plugin works with.

**What Bathysphere still prevents:** Bathysphere never runs these steps for you, and marks each one in red as an admin step.

<a id="instructions.code"></a>

## Show steps that download or run code: {titles}

**What it allows:** Lets the plugin show you steps that download or run scripts or programs, for you to run yourself.

**Why a plugin might need it:** For example, a setup script from a tool's official website.

**What Bathysphere still prevents:** Bathysphere never runs these steps for you, and marks each one in red so you can check it first.

<a id="actions"></a>

## Ask to run these admin actions: {actions}

**What it allows:** Lets the plugin ask to make the listed system changes as admin, each only after an admin approves it.

**Why a plugin might need it:** For example, turning on automatic clock setting, which only an admin can change.

**What Bathysphere still prevents:** Bathysphere never runs the plugin's own code as admin, only reviewed actions, exactly as listed here.

<a id="actions.repeat"></a>

## Run approved admin actions again without asking

**What it allows:** Lets an action you approved run again at any time without asking, also when another program you run requests it.

**Why a plugin might need it:** For example, switching automatic clock setting on and off from the plugin.

**What Bathysphere still prevents:** Bathysphere runs only the exact action you approved, asks again after any change, and lets you revoke it in Home.

<a id="approval.admin"></a>

## Runs as admin on this device: {action}

**What it allows:** Lets this one action run with full admin rights, now and whenever it is asked for again, by the plugin or another program you run.

**Why a plugin might need it:** For example, turning on automatic clock setting, which only an admin can do.

**What Bathysphere still prevents:** Bathysphere runs only this reviewed action, exactly as shown: never the plugin's own code, and it touches only system files.

<a id="approval.password"></a>

## Enter your password to allow it (admins only)

**What it allows:** Lets you approve the action with your account's password, which works only if your account is an admin.

**Why a plugin might need it:** For example, the password you set with passwd in Desktop Mode.

**What Bathysphere still prevents:** Bathysphere never keeps the password, and after 5 wrong tries it refuses approvals for 15 minutes or until the device restarts.

<a id="approval.no-password"></a>

## No password yet? Set one in Desktop Mode first

**What it allows:** Lets you approve admin actions once your account has a password: open Konsole in Desktop Mode and run passwd.

**Why a plugin might need it:** For example, a Steam Deck's account has no password until you set one.

**What Bathysphere still prevents:** Bathysphere never accepts an empty password, so nothing can approve admin actions on an account without one.

<a id="approval.everyone"></a>

## Also allow it for everyone else on this device

**What it allows:** Lets your approval cover every user account on this device, not only yours. Shown only when there are several.

**Why a plugin might need it:** For example, a family device where each person has their own account.

**What Bathysphere still prevents:** It covers only this action with these exact values, and any user of the device can revoke it in Home.

<a id="import.decky"></a>

## Import your settings from the Decky plugin {name}

**What it allows:** Lets Bathysphere copy the settings and saved data of the Decky plugin named, which may not be this one.

**Why a plugin might need it:** For example, to keep your setup when you move from Decky to Bathysphere.

**What Bathysphere still prevents:** Bathysphere copies only that plugin's two Decky folders, within its space limit, and changes nothing in Decky.

<a id="confirm.openUrl"></a>

## Open this web page? {url}

**What it allows:** Lets this web page open in a browser once you press the button to open it.

**Why a plugin might need it:** For example, a help page or a sign-in page for an online service.

**What Bathysphere still prevents:** Bathysphere opens nothing until you press that button, and shows the site's name in bold so you can check it.

<a id="confirm.hardware"></a>

## Allow changes like this from now on? {change}

**What it allows:** Lets the plugin make this kind of change now and later without asking, until you reset it in Home or a new version asks again.

**Why a plugin might need it:** For example, the first time it sets a quiet fan or a charge limit below 80%.

**What Bathysphere still prevents:** It can't word or answer this question itself, and a new version of the plugin must ask again.

<a id="notice.debugPort"></a>

## Lets programs on this device control Steam

**What it allows:** Lets Bathysphere show plugin features inside Steam, using a Steam developer setting that other programs on this device can use too. On some Steam versions or setups, web pages you open or other devices on your network can use it as well, and the notice then says so.

**Why a plugin might need it:** For example, to show plugin tabs in the Quick Access menu or sections on game pages.

**What Bathysphere still prevents:** Bathysphere never gives plugins this control: they reach Steam only through functions it has reviewed.

<a id="notice.debugPort.web"></a>

## Web pages you open could also control Steam while this is on

**What it allows:** Warns that this Steam version does not check where a request to the developer setting comes from, so a web page you open could use it too.

**Why a plugin might need it:** For example, a page with hidden code could change your Steam settings while the setting is on.

**What Bathysphere still prevents:** Bathysphere never gives plugins this control: they reach Steam only through functions it has reviewed.

<a id="notice.debugPort.network"></a>

## Other devices on your network could also control Steam

**What it allows:** Warns that Steam's developer setting is open to your network on this device, not only to programs on it.

**Why a plugin might need it:** For example, another program or setting made Steam accept connections from other devices.

**What Bathysphere still prevents:** Bathysphere never gives plugins this control, and it connects only to the Steam on this device.
