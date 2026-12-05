export const enSession = {
  'session.status.connecting': 'Connecting…',
  'session.status.reconnecting': 'Reconnecting…',
  'session.status.disconnected': 'Disconnected',
  'session.status.reconnect': 'Reconnect',
  'session.status.backToConnections': 'Back to connections',

  'session.events.endedByAdminTitle': 'Ended by an administrator',
  'session.events.endedByAdminDetail': 'An administrator ended this session.',
  'session.events.accessRemovedTitle': 'Access removed',
  'session.events.accessRemovedDetail':
    'You can no longer use this connection. Ask an administrator if you need it.',
  'session.events.openedElsewhereTitle': 'Opened in another window',
  'session.events.connectionErrorTitle': 'Connection error',
  'session.events.errorDetail': '{message} ({name})',
  'session.events.connectionLostTitle': 'Connection lost',
  'session.events.connectionLostDetail': 'The connection to the server dropped and could not be restored.',

  'session.ironrdp.startFailedTitle': 'The client could not start',
  'session.ironrdp.readyTimeout':
    "IronRDP's client did not get ready. Reload the page, or reconnect with molcajete.",
  'session.ironrdp.refusedSignInTitle': 'The server refused the sign-in',
  'session.ironrdp.refusedSignInDetail': 'Check the user name and password stored for this connection.',
  'session.ironrdp.unreachableTitle': 'The remote computer could not be reached',
  'session.ironrdp.unreachableDetail':
    'molcajeted could not connect to it, or the server does not accept this kind of session.',
  'session.ironrdp.gatewayRefusedTitle': 'The gateway refused the session',
  'session.ironrdp.serverRefusedTitle': 'The server refused the connection',
  'session.ironrdp.menuDescription':
    "This session runs IronRDP in the browser. Recording, sharing, the file panel and the performance stats come with molcajete's client.",
  'session.ironrdp.reconnectWithMolcajete': 'Reconnect with molcajete',

  'session.ticket.cannotOpenTitle': 'This link cannot be opened',

  'session.joined.notAvailableTitle': 'This session is not available',
  'session.joined.notAvailableDetail': 'The link has expired or was revoked, or the session has ended.',
  'session.joined.accessRemovedDetail': 'The link was revoked, or sharing is turned off.',
  'session.joined.recordedToast': 'This session is being recorded.',
  'session.joined.endedTitle': 'The session has ended',
  'session.joined.endedDetail': 'Its owner disconnected.',
  'session.joined.fallbackName': 'Shared session',
  'session.joined.subtitleWatching': "{owner}'s session · watching",
  'session.joined.subtitleControlling': "{owner}'s session · you can control it",
  'session.joined.clipboardDescription': 'Text here is sent to the remote clipboard.',
  'session.joined.fitDescription':
    "How the picture is shown when its size differs from this window. The owner's window decides the size.",
  'session.joined.leave': 'Leave',

  'session.menu.label': 'Session menu',
  'session.menu.shortcutToClose': '{key} to close',
  'session.menu.tabControls': 'Tools',
  'session.menu.tabDisplay': 'Display & input',
  'session.menu.tabShare': 'Share & record',
  'session.menu.files': 'Files',
  'session.menu.clipboard': 'Clipboard',
  'session.menu.manualClipboard': 'Manual clipboard',
  'session.menu.clipboardAttention': 'Clipboard permission needs attention',
  'session.menu.clipboardDisabled': 'Copying and pasting are turned off for this connection.',
  'session.menu.clipboardSync': 'Sync clipboard automatically',
  'session.menu.clipboardSyncBoth': 'Copies between this device and the remote session automatically.',
  'session.menu.clipboardSyncCopyOnly': 'Copies from the remote session to this device automatically.',
  'session.menu.clipboardSyncPasteOnly':
    'Sends text copied on this device to the remote session automatically.',
  'session.menu.clipboardAllow': 'Allow clipboard access',
  'session.menu.clipboardPermissionPrompt':
    'Allow clipboard access so text you copy on this device reaches the remote session automatically.',
  'session.menu.clipboardPermissionDenied':
    'Clipboard access is blocked in your browser settings. Use the field below to send text manually.',
  'session.menu.clipboardAutoPasteUnsupported':
    'This browser does not allow background clipboard reads. Use the field below to send text.',
  'session.menu.clipboardBoth':
    'Text here is sent to the remote clipboard; copies on the remote side show up here.',
  'session.menu.clipboardCopyOnly':
    'Copies on the remote side show up here. Pasting into the remote side is turned off.',
  'session.menu.clipboardPasteOnly':
    'Text here is sent to the remote clipboard. Copying from the remote side is turned off.',
  'session.menu.touchPasteHint':
    'Paste, in the bar under the terminal, pastes from this device, or this text where the browser does not share its clipboard.',
  'session.menu.terminalCopyShortcut': '{key} copies the selected text',
  'session.menu.terminalPasteShortcut': '{key} pastes from this computer',
  'session.menu.terminalHeading': 'Terminal',
  'session.menu.textSize': 'Text size',
  'session.menu.textSizeDescription':
    'Kept for this connection in this browser. On a touch screen, pinching the terminal changes it too.',
  'session.menu.textSizeUnit': '{size} pt',
  'session.menu.showTerminalKeys': 'Show terminal keys',
  'session.menu.showTerminalKeysDescription':
    'Esc, Tab, Ctrl, Alt and the arrow keys in a bar under the terminal, for typing on an on-screen keyboard.',
  'session.menu.displayHeading': 'Display',
  'session.menu.remoteScale': 'Remote scale',
  'session.menu.remoteScaleDescription':
    'Text and apps on the remote desktop. Some apps only adjust after they restart or after you sign out.',
  'session.menu.cannotChangeDisplay': 'This server cannot change its display while connected.',
  'session.menu.resizeToWindow': 'Resize to window',
  'session.menu.resizeToWindowDescription': 'The remote desktop takes the size of this window.',
  'session.menu.fit': 'Fit',
  'session.menu.fitDescription': 'How the picture is shown when its size differs from this window.',
  'session.menu.fitWindow': 'Fit to window',
  'session.menu.fitNative': 'Native (1:1)',
  'session.menu.fullScreenVideo': 'Stream the whole screen as video',
  'session.menu.fullScreenVideoDescription':
    'Smoother for games, 3D and full-screen video. Text looks blurry while the screen moves and sharp again once it stops.',
  'session.menu.showKeyBar': 'Show key bar',
  'session.menu.showKeyBarDescription':
    'Esc, Tab, Cmd, Ctrl, Alt, Shift and the arrow keys in a bar under the screen, for this session only.',
  'session.menu.inputHeading': 'Input',
  'session.menu.captureKeyboard': 'Capture keyboard (full screen)',
  'session.menu.captureKeyboardDescMac':
    'Sends browser shortcuts such as Cmd+W, Cmd+T, Cmd+N and Cmd+Q to the remote session. Hold Esc to exit full screen. System shortcuts such as Cmd+Tab and Cmd+Space may still be handled by macOS.',
  'session.menu.captureKeyboardDescOther':
    'Sends browser shortcuts such as Ctrl+W, Ctrl+T and Ctrl+N to the remote session. Hold Esc to exit full screen.',
  'session.menu.captureKeyboardFailedToast': 'Could not enter full screen to capture keyboard shortcuts.',
  'session.menu.toolsHeading': 'Session',
  'session.menu.remoteComposition': 'Compose Korean on the remote computer',
  'session.menu.remoteCompositionDescMac':
    'Each key shows up as you press it, and the remote computer turns the keys into Hangul. Switch between Hangul and English with Caps Lock.',
  'session.menu.remoteCompositionDescOther':
    'Each key shows up as you press it, and the remote computer turns the keys into Hangul. Switch between Hangul and English with the 한/영 key or right Alt.',
  'session.menu.reconnectWithIronRdp': 'Reconnect with IronRDP',
  'session.menu.reconnectWithIronRdpDescription':
    'Runs RDP in this browser for less delay. Recording, sharing and the file panel are not available there.',
  'session.menu.showStats': 'Show performance stats',
  'session.menu.ctrlAltDel': 'Ctrl+Alt+Del',
  'session.menu.disconnect': 'Disconnect',

  'session.scale.automatic': 'Automatic (follow this screen)',

  'session.page.textSizeToast': 'Text size: {size} pt',
  'session.page.nothingToPasteToast':
    'Nothing to paste. If the browser does not share its clipboard, put the text in the Clipboard field of the session menu.',
  'session.page.adminWatchingToast': '{username}, an administrator, is watching this session.',
  'session.page.joinedWatchToast': '{username} joined this session to watch.',
  'session.page.joinedControlToast': '{username} joined this session.',
  'session.page.leftToast': '{username} left this session.',

  'session.copy.copiedToast': 'Copied to the clipboard.',
  'session.copy.blockedWithShortcut':
    'The browser did not allow copying the selection. Press {key} to copy it.',
  'session.copy.blocked': 'The browser did not allow copying the selection.',
  'session.copy.offerCopy': 'The browser did not copy the selection by itself.',
  'session.copy.offerCopyDesktop': 'Remote clipboard text could not be copied automatically.',
  'session.copy.button': 'Copy',

  'session.badges.linkOpenHint': '{key} + click to open in a new tab',
  'session.badges.unstableLabel': 'Unstable',
  'session.badges.unstableText': 'Connection unstable',
  'session.badges.adminOneWatching': '{names} (administrator) is watching',
  'session.badges.adminManyWatching': '{names} (administrator) are watching',
  'session.badges.onePersonConnected': '1 person is connected to this session',
  'session.badges.manyPeopleConnected': '{count} people are connected to this session',
  'session.badges.audioHint': 'Click or press a key to turn on sound',
  'session.badges.readOnly': 'Read-only',
  'session.badges.recording': 'Recording',

  'session.guide.touchTitle': 'The terminal by touch',
  'session.guide.touchSubtitle': 'Typing, scrolling, copying and the session menu.',
  'session.guide.menuTitle': 'The session menu',
  'session.guide.menuSubtitle': 'Clipboard, display scale, keyboard options and disconnecting.',
  'session.guide.copyPasteHeading': 'Copy and paste',
  'session.guide.captureKeyboardHeading': 'Browser shortcuts',
  'session.guide.captureKeyboardWay':
    'Turn on Capture keyboard (full screen) in the session menu to send shortcuts like {shortcut} to the remote session.',
  'session.guide.exitCaptureWayMac':
    'Hold this key to exit full screen. System shortcuts like Cmd+Tab and Cmd+Space may still be handled by macOS.',
  'session.guide.exitCaptureWayOther': 'Hold this key to exit full screen.',
  'session.guide.gotIt': 'Got it',
  'session.guide.menuButtonWay':
    'Click the menu button on the screen. Drag it wherever it is out of your way.',
  'session.guide.menuShortcutWay': 'Or press these three keys together.',
  'session.guide.copyWay': 'Copies the selected text. Selecting text with the mouse copies it too.',
  'session.guide.pasteWay': 'Pastes text from this computer.',
  'session.guide.linkWay': 'Hold this key and click a link to open it in a new tab.',
  'session.guide.touchTapWay': 'Tap the terminal to open the keyboard.',
  'session.guide.touchScrollWay': 'Drag up or down to scroll through earlier output.',
  'session.guide.touchSelectWay': 'Touch and hold, then drag, to select text. Lifting copies it.',
  'session.guide.touchPinchWay': 'Pinch to make the text smaller or larger.',
  'session.guide.touchLinkWay': 'Tap a link, then Open, to open it in a new tab.',
  'session.guide.touchBarWay':
    'The bar under the terminal has Esc, Tab, Ctrl and the arrow keys. Its last two buttons show or hide the keyboard and open the session menu.',

  'session.keyBar.locked': '{label}, locked',
  'session.keyBar.left': 'Left',
  'session.keyBar.down': 'Down',
  'session.keyBar.up': 'Up',
  'session.keyBar.right': 'Right',
  'session.keyBar.openLink': 'Open',
  'session.keyBar.terminalKeys': 'Terminal keys',
  'session.keyBar.desktopKeys': 'Desktop keys',
  'session.keyBar.paste': 'Paste',
  'session.keyBar.hideKeyboard': 'Hide keyboard',
  'session.keyBar.showKeyboard': 'Show keyboard',

  'session.credentials.title': 'Credentials required',

  'session.drop.title': 'Drop to upload',
  'session.drop.home': 'Files go to your home folder.',
  'session.drop.drive': 'Files go to the {name} drive.',

  'session.files.title': 'Files',
  'session.files.refresh': 'Refresh',
  'session.files.noFilesTitle': 'No files',
  'session.files.noFilesDescription':
    'This connection does not share files. An administrator can turn on SFTP or a drive for it.',
  'session.files.location': 'Location',
  'session.files.folderBreadcrumbs': 'Folder',
  'session.files.uploadPlaceholder': 'Upload to this folder',
  'session.files.transfersHeading': 'Transfers',
  'session.files.largeDownloadTitle': 'Download through memory?',
  'session.files.largeDownloadDescription':
    'This browser cannot write a download straight to disk, so the whole file ({size}) is kept in memory until it is saved. A file this large may slow down or crash the tab. Chrome and Edge write it to disk as it arrives.',
  'session.files.largeDownloadAction': 'Download anyway',
  'session.files.loadingFolder': 'Loading the folder',
  'session.files.folderLoadError': 'The folder could not be opened',
  'session.files.emptyFolder': 'This folder is empty',
  'session.files.downloadFile': 'Download {name}',
  'session.files.transferProgress': '{name} progress',
  'session.files.cancelTransfer': 'Cancel {name}',
  'session.files.ofTotal': '{transferred} of {total}',
  'session.files.uploading': 'Uploading · {amount}',
  'session.files.downloading': 'Downloading · {amount}',
  'session.files.uploaded': 'Uploaded · {amount}',
  'session.files.downloaded': 'Downloaded · {amount}',
  'session.files.cancelled': 'Cancelled',
  'session.files.failedWithError': 'Failed: {error}',
  'session.files.failed': 'Failed',

  'session.recording.heading': 'Recording',
  'session.recording.alwaysDescription': 'Every session of this connection is recorded from start to end.',
  'session.recording.sinceDescription':
    'Recording since {time}. Others in the session see that it is recorded.',
  'session.recording.stop': 'Stop recording',
  'session.recording.stoppedToast': 'Recording stopped. You can play it under Recordings.',
  'session.recording.onDemandDescription':
    'Records this session until you stop it. You can play and download the recording under Recordings.',
  'session.recording.start': 'Start recording',
  'session.recording.startedToast': 'Recording started.',

  'session.sharing.heading': 'Sharing',
  'session.sharing.nobodyConnected': 'Nobody else is connected.',
  'session.sharing.connectedList': 'Connected',
  'session.sharing.linksList': 'Links',
  'session.sharing.viewOnly': 'View only',
  'session.sharing.canControl': 'Can control',
  'session.sharing.participantShadow': 'An administrator, watching',
  'session.sharing.participantWatching': 'Watching through a link',
  'session.sharing.participantControl': 'Can control the session',
  'session.sharing.until': 'Until {time}',
  'session.sharing.untilWithJoined': 'Until {time} · {joined} joined',
  'session.sharing.copyLink': 'Copy link',
  'session.sharing.revokeLink': 'Revoke link',
  'session.sharing.copiedToast': 'Link copied. Anyone signed in to molcajete can open it.',
  'session.sharing.copyManualToast': 'Copy this link: {url}',
  'session.sharing.revokedToast': 'Link revoked. Whoever joined through it was disconnected.',
  'session.sharing.peopleWithLink': 'People with the link',
  'session.sharing.canWatch': 'Can watch',
  'session.sharing.canWatchAndControl': 'Can watch and control',
  'session.sharing.expiresAfter': 'Link expires after',
  'session.sharing.expiresDescription': 'The link also stops working when you disconnect.',
  'session.sharing.createAndCopy': 'Create and copy link',
  'session.sharing.duration15m': '15 minutes',
  'session.sharing.duration1h': '1 hour',
  'session.sharing.duration8h': '8 hours',
  'session.sharing.duration24h': '24 hours',
  'session.sharing.durationMinutes': '{minutes} minutes',

  'session.plugin.startFailedTitle': 'The plugin session could not start',
  'session.plugin.menuDescription':
    'This session runs inside an external protocol plugin. Recording and session sharing are managed by the plugin when supported.',
} as const;
