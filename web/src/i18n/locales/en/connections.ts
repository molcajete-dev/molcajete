export const enConnections = {
  'connections.page.title': 'Connections',
  'connections.page.loadError': 'Could not load connections',
  'connections.page.connect': 'Connect',
  'connections.page.newConnection': 'New connection',
  'connections.page.newFolder': 'New folder',
  'connections.page.userEmptyTitle': 'No connections yet',
  'connections.page.userEmptyDescription': 'Ask an administrator to give you access to a connection.',
  'connections.page.managerEmptyDescription':
    'Add a VNC, RDP, SSH, Telnet or Kubernetes connection to get started.',
  'connections.page.moveToMenu': 'Move to…',
  'connections.page.accessMenu': 'Access…',
  'connections.page.newConnectionHere': 'New connection here',
  'connections.page.newFolderHere': 'New folder here',
  'connections.page.renameMenu': 'Rename',
  'connections.page.savedToast': 'Saved {name}.',
  'connections.page.movedToast': 'Moved {name} to {folder}.',
  'connections.page.savedAccessToast': 'Saved access to {name}.',
  'connections.page.deletedToast': 'Deleted {name}.',
  'connections.page.deleteTitle': 'Delete {name}?',
  'connections.page.deleteFolderDescription':
    'What it holds moves up to the folder above. Grants on this folder are removed, so users may lose access to the connections in it.',
  'connections.page.deleteConnectionDescription':
    'Users lose access to this connection. Open sessions keep running until they disconnect.',

  'connections.columns.protocol': 'Protocol',
  'connections.columns.target': 'Target',
  'connections.columns.via': 'Via',
  'connections.columns.notSet': 'Not set',
  'connections.columns.defaultGuacd': 'Default guacd',

  'connections.tree.searchLabel': 'Search connections',
  'connections.tree.searchPlaceholder': 'Search by name, host or folder',
  'connections.tree.nothingMatchesTitle': 'Nothing matches',
  'connections.tree.nothingMatchesDescription': 'No folder or connection matches “{query}”.',

  'connections.drawer.label': 'Connection',
  'connections.drawer.loadError': 'Could not load the connection',
  'connections.drawer.newTitle': 'New connection',
  'connections.drawer.editTitle': 'Edit connection',
  'connections.drawer.createSubmit': 'Create connection',

  'connections.tabs.connection': 'Connection',
  'connections.tabs.display': 'Display & input',
  'connections.tabs.features': 'Features',
  'connections.tabs.advanced': 'Network & advanced',

  'connections.form.idLabel': 'Id',
  'connections.form.idDescription': "Used in the connection's address. Letters, digits, '-', '_' and '.'.",
  'connections.form.idPreview': 'ID: {id}',
  'connections.form.idAuto': 'auto-generated',
  'connections.form.editId': 'Edit',
  'connections.form.protocolLabel': 'Protocol',
  'connections.form.folderLabel': 'Folder',
  'connections.form.folderDescription': 'Users and groups granted the folder can open the connection.',
  'connections.form.topLevel': 'Top level',
  'connections.form.protocolSettings': '{protocol} settings',
  'connections.form.security': 'Security',
  'connections.form.display': 'Display',
  'connections.form.visualEffects': 'Visual effects',
  'connections.form.devices': 'Devices',
  'connections.form.clipboardAndInput': 'Clipboard and input',
  'connections.form.desktopKeyBarLabel': 'Show key bar by default',
  'connections.form.desktopKeyBarDescription':
    'Shows Esc, Tab, Cmd, Ctrl, Alt, Shift and the arrow keys in a bar under the remote desktop, so browser-reserved shortcuts such as Cmd+T can be sent to the remote host. Users can still toggle it for their session from the session menu.',
  'connections.form.validation.missingName': 'Give the connection a name.',
  'connections.form.validation.invalidPort': 'The guacd port must be a number.',
  'connections.form.validation.invalidTimeout': 'The handshake timeout must be 1 to 3600 seconds.',
  'connections.form.validation.invalidTmuxSession':
    'The tmux session name can have up to 64 letters, digits, hyphens and underscores.',

  'connections.param.defaultPlaceholder': 'Default',
  'connections.secret.storedPlaceholder': 'Saved — type to replace',
  'connections.secret.clearedPlaceholder': 'Removed when you save',
  'connections.secret.clear': 'Clear the saved {label}',
  'connections.secret.keep': 'Keep the saved {label}',

  'connections.folderDialog.newTitle': 'New folder',
  'connections.folderDialog.renameTitle': 'Rename folder',
  'connections.folderDialog.inParent': 'In {parent}',
  'connections.folderDialog.createSubmit': 'Create folder',
  'connections.folderDialog.missingName': 'Give the folder a name.',

  'connections.moveDialog.title': 'Move {name}',
  'connections.moveDialog.folderSubtitle': 'Everything in the folder moves with it.',
  'connections.moveDialog.submit': 'Move',
  'connections.moveDialog.label': 'Move to',
  'connections.moveDialog.description':
    'Users and groups granted the new folder can open it; grants on the folders it leaves stop applying.',

  'connections.accessDialog.title': 'Access to {name}',
  'connections.accessDialog.folderSubtitle':
    'Covers every connection in this folder and the folders inside it.',
  'connections.accessDialog.connectionSubtitle': 'Users and groups that can open this connection.',
  'connections.accessDialog.loadError': 'Could not load access',
  'connections.accessDialog.users': 'Users',
  'connections.accessDialog.noUsers': 'No users',
  'connections.accessDialog.searchUsers': 'Search users',
  'connections.accessDialog.groups': 'Groups',
  'connections.accessDialog.noGroups': 'No groups',
  'connections.accessDialog.searchGroups': 'Search groups',

  'connections.advanced.daemonHeading': 'Daemon override',
  'connections.advanced.description':
    "Send this connection to another guacd or molcajeted instead of the gateway's default.",
  'connections.advanced.guacdHost': 'guacd host',
  'connections.advanced.guacdPort': 'guacd port',
  'connections.advanced.sameAsGateway': "Same as the gateway's guacd",
  'connections.advanced.invalidPort': 'Enter a port number.',
  'connections.advanced.timeout': 'Handshake timeout (seconds)',
  'connections.advanced.timeoutDescription': 'How long to wait for guacd to reach the remote desktop.',
  'connections.advanced.invalidTimeout': 'Enter 1 to 3600 seconds.',
  'connections.advanced.otherParameters': 'Other parameters',
  'connections.advanced.otherParametersDescription':
    'Any other guacd parameter, such as color-depth or enable-audio.',
  'connections.advanced.parameter': 'Parameter',
  'connections.advanced.value': 'Value',
  'connections.advanced.removeParameter': 'Remove {name}',
  'connections.advanced.unnamedParameter': 'parameter',
  'connections.advanced.addParameter': 'Add parameter',

  'connections.rdpClient.heading': 'Client',
  'connections.rdpClient.recordedDisabled':
    'Recorded sessions use molcajete. Turn off Record sessions to choose IronRDP.',
  'connections.rdpClient.openWith': 'Open sessions with',
  'connections.rdpClient.openWithDescription':
    'IronRDP runs RDP in the browser and molcajeted only passes the connection through: less delay, but no recording, sharing, file panel or performance stats. The stored password stays on the server either way.',
  'connections.rdpClient.allowSwitch': 'Allow switching in the session menu',
  'connections.rdpClient.allowSwitchDescription':
    'Users can reconnect with the other client during a session.',

  'connections.recording.heading': 'Recording',
  'connections.recording.record': 'Record sessions',
  'connections.recording.recordDescription':
    'Every session is saved for administrators to play back under Recordings.',
  'connections.recording.onDemand': 'Allow recording from the session menu',
  'connections.recording.onDemandDescription':
    'The user of a session can start and stop recording it. They can play and download what they record; administrators see it too.',
  'connections.recording.offInGatewayTitle': 'Recording is turned off in the gateway configuration',
  'connections.recording.offInGatewayDescription':
    'Sessions are not recorded until [recordings] enabled is true.',
  'connections.recording.mouse': 'Record the mouse',
  'connections.recording.mouseDescription': 'Shows where the pointer was and what was clicked.',
  'connections.recording.keys': 'Record key presses',
  'connections.recording.keysDescription':
    'Keeps every key typed, so the recording can show what was entered.',
  'connections.recording.keysWarningTitle': 'Key presses include passwords',
  'connections.recording.keysWarningAllAdmins':
    'Anything typed during the session, passwords too, can be read from the recording by every administrator.',
  'connections.recording.keysWarningWithUser':
    'Anything typed while recording, passwords too, can be read from the recording by every administrator and by the user who recorded it.',
  'connections.recording.molcajeteFormats': "Keep molcajete's image and video formats",
  'connections.recording.molcajeteFormatsDescription':
    'Uses less bandwidth with molcajeted, but only molcajete can play the recording; the Guacamole player and guacenc cannot.',

  'connections.fileTransfer.heading': 'File transfer',
  'connections.fileTransfer.maxFileSize': 'Largest file (MiB)',
  'connections.fileTransfer.maxFileSizeDescription':
    'Bigger files are refused in both directions. Only molcajeted enforces it.',
  'connections.fileTransfer.noLimit': 'No limit',
  'connections.fileTransfer.enableSftp': 'Transfer files over SFTP',
  'connections.fileTransfer.enableSftpDescription':
    'Users can browse, upload and download files with the same login as the terminal.',
  'connections.fileTransfer.sftpRoot': 'Root folder',
  'connections.fileTransfer.sftpRootDescription':
    'Where browsing starts. Files outside it can still be reached in the terminal.',
  'connections.fileTransfer.sftpDisableDownload': 'Block downloads',
  'connections.fileTransfer.sftpDisableUpload': 'Block uploads',
  'connections.fileTransfer.enableDrive': 'Share a drive',
  'connections.fileTransfer.enableDriveDescription':
    'A folder on the molcajeted host shows up as a drive in the remote session, and users upload and download its files in the browser.',
  'connections.fileTransfer.drivePath': 'Folder on the molcajeted host',
  'connections.fileTransfer.drivePathDescription':
    'Every user of this connection shares it. Give each connection a folder of its own.',
  'connections.fileTransfer.createDrivePath': 'Create the folder if it is missing',
  'connections.fileTransfer.createDrivePathDescription': 'Only the last folder of the path is created.',
  'connections.fileTransfer.driveName': 'Drive name',
  'connections.fileTransfer.disableDownload': 'Block downloads to the browser',
  'connections.fileTransfer.disableUpload': 'Block uploads from the browser',

  'connections.jumpHosts.heading': 'SSH jump hosts',
  'connections.jumpHosts.description':
    'Reach a server that only a bastion can reach. Missing passwords are asked for when the session starts.',
  'connections.jumpHosts.hosts': 'Jump hosts',
  'connections.jumpHosts.hostsDescription':
    'One per line, in the order they are passed through: user@host or user@host:port. Only molcajeted connects through them.',
  'connections.jumpHosts.usernameDescription': 'For jump hosts listed without one.',
  'connections.jumpHosts.privateKey': 'Private key',
  'connections.jumpHosts.passphrase': 'Key passphrase',
  'connections.jumpHosts.hostKey': 'Host key',
  'connections.jumpHosts.hostKeyDescription':
    'Connect only if the jump host presents this key: a known_hosts line, a public key or a SHA256 fingerprint. Without it any key is accepted.',
  'connections.jumpHosts.requiredUsername': 'Jump host username',
  'connections.jumpHosts.requiredPassword': 'Jump host password',
  'connections.jumpHosts.requiredHopPassword': 'Jump host {hop} password',

  'connections.protocols.hostname': 'Hostname',
  'connections.protocols.port': 'Port',
  'connections.protocols.passwordDescription':
    'Leave it empty to type it in when connecting instead of storing it.',
  'connections.protocols.vncUsernameDescription': 'Only for servers that ask for one.',
  'connections.protocols.readOnly': 'Read-only',
  'connections.protocols.readOnlyDescription':
    'Users see the session, but their keys, clicks and touches are not sent.',
  'connections.protocols.disableCopy': 'Block copying from the remote side',
  'connections.protocols.disableCopyDescription':
    "Text copied on the remote computer does not reach the user's clipboard.",
  'connections.protocols.disablePaste': 'Block pasting into the remote side',
  'connections.protocols.disablePasteDescription': "The user's clipboard is not sent to the remote computer.",
  'connections.protocols.trafficNote': 'Each enabled effect sends more over the network.',
  'connections.protocols.rdp.wallpaper': 'Show the desktop wallpaper',
  'connections.protocols.rdp.wallpaperDesc': 'Instead of a plain black desktop.',
  'connections.protocols.rdp.theming': 'Window themes',
  'connections.protocols.rdp.themingDesc': 'Themed window borders, buttons and controls.',
  'connections.protocols.rdp.fontSmoothing': 'Font smoothing (ClearType)',
  'connections.protocols.rdp.fontSmoothingDesc': 'Text with smooth edges instead of jagged ones.',
  'connections.protocols.rdp.fullWindowDrag': 'Show window contents while dragging',
  'connections.protocols.rdp.fullWindowDragDesc': 'Instead of only an outline.',
  'connections.protocols.rdp.composition': 'Desktop composition (transparency, shadows)',
  'connections.protocols.rdp.compositionDesc': 'Transparent window borders and shadows.',
  'connections.protocols.rdp.menuAnimations': 'Menu animations',
  'connections.protocols.rdp.menuAnimationsDesc': 'Menus fade and slide open.',
  'connections.protocols.rdp.domain': 'Domain',
  'connections.protocols.rdp.security': 'Security mode',
  'connections.protocols.rdp.security.any': 'Negotiate (any)',
  'connections.protocols.rdp.security.nla': 'NLA',
  'connections.protocols.rdp.security.nlaExt': 'Extended NLA',
  'connections.protocols.rdp.security.tls': 'TLS',
  'connections.protocols.rdp.security.rdp': 'RDP encryption',
  'connections.protocols.rdp.security.vmconnect': 'Hyper-V / VMConnect',
  'connections.protocols.rdp.ignoreCert': 'Ignore server certificate',
  'connections.protocols.rdp.ignoreCertDesc': 'Accept self-signed certificates.',
  'connections.protocols.rdp.serverLayout': 'Keyboard layout',
  'connections.protocols.rdp.serverLayoutDesc':
    'The layout of the remote session. Korean lets the remote computer compose Hangul and enables its 한/영 and 한자 keys.',
  'connections.protocols.rdp.layout.enUs': 'English (US)',
  'connections.protocols.rdp.layout.koKr': 'Korean',
  'connections.protocols.rdp.layout.failsafe': 'Any (send text as Unicode)',
  'connections.protocols.rdp.resizeMethod': 'Resize the remote desktop to the window',
  'connections.protocols.rdp.resizeMethodDesc':
    'The remote desktop takes the size of the browser window and follows it.',
  'connections.protocols.rdp.dpi': 'Display scale',
  'connections.protocols.rdp.dpiDesc': 'Size of text and apps on the remote desktop.',
  'connections.protocols.rdp.enableAudioInput': 'Redirect microphone',
  'connections.protocols.rdp.enableAudioInputDesc':
    'Lets users send their browser microphone into the remote Windows session (molcajeted).',
  'connections.protocols.rdp.enableCamera': 'Redirect camera',
  'connections.protocols.rdp.enableCameraDesc':
    'Lets users share their browser webcam with apps in the remote Windows session.',
  'connections.protocols.ssh.privateKey': 'Private key',
  'connections.protocols.ssh.passphrase': 'Key passphrase',
  'connections.protocols.ssh.fontSize': 'Font size',
  'connections.protocols.ssh.tmuxSession': 'Open in tmux session',
  'connections.protocols.ssh.tmuxSessionDescription':
    'The terminal opens in the tmux session of this name, and again when you reconnect. tmux must be installed on the remote host.',
  'connections.protocols.k8s.namespace': 'Namespace',
  'connections.protocols.k8s.pod': 'Pod',
  'connections.protocols.k8s.container': 'Container',
  'connections.protocols.k8s.useSsl': 'Use TLS',

  'connections.pluginActions.waiting': 'Waiting for the remote host…',
  'connections.pluginActions.completed': 'Action completed.',
  'connections.pluginActions.saveToKeep': 'Save the connection to store the updated parameters.',
  'connections.pluginActions.failed': 'Action failed.',
} as const;
