import type {enSession} from '../en/session';

export const koSession = {
  'session.status.connecting': '연결 중…',
  'session.status.reconnecting': '다시 연결 중…',
  'session.status.disconnected': '연결 끊김',
  'session.status.reconnect': '다시 연결',
  'session.status.backToConnections': '연결 목록으로 돌아가기',

  'session.events.endedByAdminTitle': '관리자가 종료함',
  'session.events.endedByAdminDetail': '관리자가 이 세션을 종료했습니다.',
  'session.events.accessRemovedTitle': '접근 권한 제거됨',
  'session.events.accessRemovedDetail':
    '더 이상 이 연결을 사용할 수 없습니다. 필요하면 관리자에게 문의하세요.',
  'session.events.openedElsewhereTitle': '다른 창에서 열림',
  'session.events.connectionErrorTitle': '연결 오류',
  'session.events.errorDetail': '{message} ({name})',
  'session.events.connectionLostTitle': '연결 끊어짐',
  'session.events.connectionLostDetail': '서버와의 연결이 끊어졌으며 복구할 수 없었습니다.',

  'session.ironrdp.startFailedTitle': '클라이언트를 시작할 수 없습니다',
  'session.ironrdp.readyTimeout':
    'IronRDP 클라이언트가 준비되지 않았습니다. 페이지를 새로고침하거나 molcajete로 다시 연결하세요.',
  'session.ironrdp.refusedSignInTitle': '서버가 로그인을 거부했습니다',
  'session.ironrdp.refusedSignInDetail': '이 연결에 저장된 사용자 이름과 비밀번호를 확인하세요.',
  'session.ironrdp.unreachableTitle': '원격 컴퓨터에 연결할 수 없습니다',
  'session.ironrdp.unreachableDetail':
    'molcajeted가 연결할 수 없거나 서버가 이 종류의 세션을 허용하지 않습니다.',
  'session.ironrdp.gatewayRefusedTitle': '게이트웨이가 세션을 거부했습니다',
  'session.ironrdp.serverRefusedTitle': '서버가 연결을 거부했습니다',
  'session.ironrdp.menuDescription':
    '이 세션은 브라우저에서 IronRDP를 실행합니다. 녹화, 공유, 파일 패널 및 성능 통계는 molcajete 클라이언트에서 제공됩니다.',
  'session.ironrdp.reconnectWithMolcajete': 'molcajete로 다시 연결',

  'session.ticket.cannotOpenTitle': '이 링크를 열 수 없습니다',

  'session.joined.notAvailableTitle': '이 세션을 사용할 수 없습니다',
  'session.joined.notAvailableDetail': '링크가 만료되었거나 해지되었으며, 또는 세션이 종료되었습니다.',
  'session.joined.accessRemovedDetail': '링크가 해지되었거나 공유가 꺼져 있습니다.',
  'session.joined.recordedToast': '이 세션은 녹화되고 있습니다.',
  'session.joined.endedTitle': '세션이 종료되었습니다',
  'session.joined.endedDetail': '소유자가 연결을 끊었습니다.',
  'session.joined.fallbackName': '공유 세션',
  'session.joined.subtitleWatching': '{owner}의 세션 · 보기 전용',
  'session.joined.subtitleControlling': '{owner}의 세션 · 제어 가능',
  'session.joined.clipboardDescription': '여기에 입력한 텍스트가 원격 클립보드로 전송됩니다.',
  'session.joined.fitDescription':
    '원격 화면 크기가 이 창과 다를 때 표시하는 방식입니다. 실제 화면 크기는 소유자의 창이 결정합니다.',
  'session.joined.leave': '나가기',

  'session.menu.label': '세션 메뉴',
  'session.menu.shortcutToClose': '닫기: {key}',
  'session.menu.tabControls': '클립보드·도구',
  'session.menu.tabDisplay': '화면·입력',
  'session.menu.tabShare': '공유·녹화',
  'session.menu.files': '파일',
  'session.menu.clipboard': '클립보드',
  'session.menu.manualClipboard': '수동 클립보드',
  'session.menu.clipboardAttention': '클립보드 권한 확인 필요',
  'session.menu.clipboardDisabled': '이 연결에서는 복사 및 붙여넣기가 꺼져 있습니다.',
  'session.menu.clipboardSync': '클립보드 자동 동기화',
  'session.menu.clipboardSyncBoth': '이 기기와 원격 세션의 클립보드를 양방향으로 자동 동기화합니다.',
  'session.menu.clipboardSyncCopyOnly': '원격 세션에서 복사한 텍스트를 이 기기로 자동 동기화합니다.',
  'session.menu.clipboardSyncPasteOnly': '이 기기에서 복사한 텍스트를 원격 세션으로 자동 전송합니다.',
  'session.menu.clipboardAllow': '클립보드 접근 허용',
  'session.menu.clipboardPermissionPrompt':
    '이 기기에서 복사한 텍스트를 원격 세션으로 자동 전송하려면 클립보드 접근을 허용하세요.',
  'session.menu.clipboardPermissionDenied':
    '브라우저 설정에서 클립보드 접근이 차단되어 있습니다. 아래 입력란으로 직접 전송할 수 있습니다.',
  'session.menu.clipboardAutoPasteUnsupported':
    '이 브라우저는 백그라운드 클립보드 읽기를 지원하지 않습니다. 아래 입력란으로 텍스트를 전송하세요.',
  'session.menu.clipboardBoth':
    '여기에 입력한 텍스트는 원격 클립보드로 전송되며, 원격에서 복사한 내용은 여기에 표시됩니다.',
  'session.menu.clipboardCopyOnly':
    '원격에서 복사한 내용이 여기에 표시됩니다. 원격으로 붙여넣기는 꺼져 있습니다.',
  'session.menu.clipboardPasteOnly':
    '여기에 입력한 텍스트가 원격 클립보드로 전송됩니다. 원격에서 복사는 꺼져 있습니다.',
  'session.menu.touchPasteHint':
    '터미널 아래 바의 붙여넣기 버튼은 이 기기의 클립보드를 사용하며, 브라우저가 클립보드를 공유하지 않을 때는 여기의 텍스트를 붙여넣습니다.',
  'session.menu.terminalCopyShortcut': '{key} 선택한 텍스트 복사',
  'session.menu.terminalPasteShortcut': '{key} 이 컴퓨터에서 붙여넣기',
  'session.menu.terminalHeading': '터미널',
  'session.menu.textSize': '글자 크기',
  'session.menu.textSizeDescription':
    '이 브라우저의 해당 연결에 저장됩니다. 터치 화면에서는 두 손가락으로 확대/축소해도 변경됩니다.',
  'session.menu.textSizeUnit': '{size} pt',
  'session.menu.showTerminalKeys': '터미널 키 표시',
  'session.menu.showTerminalKeysDescription':
    '화상 키보드에서 입력할 수 있도록 터미널 아래에 Esc, Tab, Ctrl 및 방향키 바를 표시합니다.',
  'session.menu.displayHeading': '디스플레이',
  'session.menu.remoteScale': '원격 배율',
  'session.menu.remoteScaleDescription':
    '원격 데스크톱의 텍스트와 앱 크기입니다. 일부 앱은 다시 시작하거나 로그아웃한 뒤에만 반영됩니다.',
  'session.menu.cannotChangeDisplay': '이 서버는 연결 중에 디스플레이 설정을 바꿀 수 없습니다.',
  'session.menu.resizeToWindow': '창 크기에 맞추기',
  'session.menu.resizeToWindowDescription': '원격 데스크톱이 이 창 크기를 따라갑니다.',
  'session.menu.fit': '화면 맞춤',
  'session.menu.fitDescription': '원격 화면 크기가 이 창과 다를 때 표시하는 방식입니다.',
  'session.menu.fitWindow': '창에 맞추기',
  'session.menu.fitNative': '원본 (1:1)',
  'session.menu.fullScreenVideo': '전체 화면을 비디오로 스트리밍',
  'session.menu.fullScreenVideoDescription':
    '게임, 3D 및 전체 화면 비디오가 더 부드러워집니다. 화면이 움직일 때는 글자가 흐려졌다가 멈추면 다시 선명해집니다.',
  'session.menu.showKeyBar': '키 바 표시',
  'session.menu.showKeyBarDescription':
    '현재 세션 동안 화면 아래에 Esc, Tab, Cmd, Ctrl, Alt, Shift 및 방향키 바를 표시합니다.',
  'session.menu.inputHeading': '입력',
  'session.menu.captureKeyboard': '키보드 캡처 (전체 화면)',
  'session.menu.captureKeyboardDescMac':
    'Cmd+W, Cmd+T, Cmd+N, Cmd+Q 같은 브라우저 단축키를 원격 세션으로 전달합니다. 전체 화면을 나가려면 Esc 키를 길게 누르세요. Cmd+Tab, Cmd+Space 같은 시스템 단축키는 macOS가 계속 처리할 수 있습니다.',
  'session.menu.captureKeyboardDescOther':
    'Ctrl+W, Ctrl+T, Ctrl+N 같은 브라우저 단축키를 원격 세션으로 전달합니다. 전체 화면을 나가려면 Esc 키를 길게 누르세요.',
  'session.menu.captureKeyboardFailedToast': '키보드 단축키 캡처를 위해 전체 화면으로 전환할 수 없습니다.',
  'session.menu.toolsHeading': '세션 도구',
  'session.menu.remoteComposition': '원격 컴퓨터에서 한글 조합',
  'session.menu.remoteCompositionDescMac':
    '누르는 키가 즉시 전달되며 원격 컴퓨터가 한글을 조합합니다. Caps Lock으로 한/영을 전환하세요.',
  'session.menu.remoteCompositionDescOther':
    '누르는 키가 즉시 전달되며 원격 컴퓨터가 한글을 조합합니다. 한/영 키 또는 오른쪽 Alt로 전환하세요.',
  'session.menu.reconnectWithIronRdp': 'IronRDP로 다시 연결',
  'session.menu.reconnectWithIronRdpDescription':
    '지연을 줄이기 위해 브라우저에서 RDP를 실행합니다. 녹화, 공유 및 파일 패널은 사용할 수 없습니다.',
  'session.menu.showStats': '성능 통계 표시',
  'session.menu.ctrlAltDel': 'Ctrl+Alt+Del',
  'session.menu.disconnect': '연결 끊기',

  'session.scale.automatic': '자동 (이 화면 따름)',

  'session.page.textSizeToast': '글자 크기: {size} pt',
  'session.page.nothingToPasteToast':
    '붙여넣을 내용이 없습니다. 브라우저가 클립보드를 공유하지 않는다면 세션 메뉴의 클립보드 칸에 텍스트를 입력하세요.',
  'session.page.adminWatchingToast': '관리자 {username}님이 이 세션을 참관하고 있습니다.',
  'session.page.joinedWatchToast': '{username}님이 보기 전용으로 세션에 참여했습니다.',
  'session.page.joinedControlToast': '{username}님이 세션에 참여했습니다.',
  'session.page.leftToast': '{username}님이 세션을 나갔습니다.',

  'session.copy.copiedToast': '클립보드에 복사했습니다.',
  'session.copy.blockedWithShortcut':
    '브라우저에서 선택 영역 복사를 허용하지 않았습니다. {key}를 눌러 복사하세요.',
  'session.copy.blocked': '브라우저에서 선택 영역 복사를 허용하지 않았습니다.',
  'session.copy.offerCopy': '브라우저가 선택 영역을 자동으로 복사하지 못했습니다.',
  'session.copy.offerCopyDesktop': '원격 클립보드 내용을 자동으로 복사하지 못했습니다.',
  'session.copy.button': '복사',

  'session.badges.linkOpenHint': '{key} + 클릭으로 새 탭에서 열기',
  'session.badges.unstableLabel': '불안정',
  'session.badges.unstableText': '연결이 불안정함',
  'session.badges.adminOneWatching': '{names} (관리자) 참관 중',
  'session.badges.adminManyWatching': '{names} (관리자) 참관 중',
  'session.badges.onePersonConnected': '1명이 이 세션에 연결되어 있습니다',
  'session.badges.manyPeopleConnected': '{count}명이 이 세션에 연결되어 있습니다',
  'session.badges.audioHint': '소리를 켜려면 클릭하거나 아무 키나 누르세요',
  'session.badges.readOnly': '읽기 전용',
  'session.badges.recording': '녹화 중',

  'session.guide.touchTitle': '터치로 터미널 사용하기',
  'session.guide.touchSubtitle': '입력, 스크롤, 복사 및 세션 메뉴 안내입니다.',
  'session.guide.menuTitle': '세션 메뉴',
  'session.guide.menuSubtitle': '클립보드, 화면 배율, 키보드 옵션 및 연결 끊기 기능입니다.',
  'session.guide.copyPasteHeading': '복사 및 붙여넣기',
  'session.guide.captureKeyboardHeading': '브라우저 단축키',
  'session.guide.captureKeyboardWay':
    '세션 메뉴에서 키보드 캡처 (전체 화면)를 켜면 {shortcut} 같은 단축키가 원격 세션으로 전달됩니다.',
  'session.guide.exitCaptureWayMac':
    '이 키를 길게 누르면 전체 화면을 나갑니다. Cmd+Tab, Cmd+Space 같은 시스템 단축키는 macOS가 계속 처리할 수 있습니다.',
  'session.guide.exitCaptureWayOther': '이 키를 길게 누르면 전체 화면을 나갑니다.',
  'session.guide.gotIt': '확인',
  'session.guide.menuButtonWay': '화면의 메뉴 버튼을 클릭하세요. 편한 위치로 드래그해 옮길 수 있습니다.',
  'session.guide.menuShortcutWay': '또는 이 세 키를 동시에 누르세요.',
  'session.guide.copyWay': '선택한 텍스트를 복사합니다. 마우스로 텍스트를 선택해도 자동으로 복사됩니다.',
  'session.guide.pasteWay': '이 컴퓨터의 클립보드 텍스트를 붙여넣습니다.',
  'session.guide.linkWay': '이 키를 누른 채 링크를 클릭하면 새 탭에서 열립니다.',
  'session.guide.touchTapWay': '터미널을 탭하면 키보드가 열립니다.',
  'session.guide.touchScrollWay': '위아래로 드래그해 이전 출력을 스크롤하세요.',
  'session.guide.touchSelectWay': '길게 누른 뒤 드래그해 텍스트를 선택하세요. 손을 떼면 복사됩니다.',
  'session.guide.touchPinchWay': '두 손가락으로 오므리거나 벌려 글자 크기를 조절하세요.',
  'session.guide.touchLinkWay': '링크를 탭한 뒤 열기를 누르면 새 탭에서 열립니다.',
  'session.guide.touchBarWay':
    '터미널 아래 바에는 Esc, Tab, Ctrl 및 방향키가 있습니다. 마지막 두 버튼으로 키보드를 켜고 끄거나 세션 메뉴를 열 수 있습니다.',

  'session.keyBar.locked': '{label}, 고정됨',
  'session.keyBar.left': '왼쪽',
  'session.keyBar.down': '아래',
  'session.keyBar.up': '위',
  'session.keyBar.right': '오른쪽',
  'session.keyBar.openLink': '열기',
  'session.keyBar.terminalKeys': '터미널 키',
  'session.keyBar.desktopKeys': '데스크톱 키',
  'session.keyBar.paste': '붙여넣기',
  'session.keyBar.hideKeyboard': '키보드 숨기기',
  'session.keyBar.showKeyboard': '키보드 표시',

  'session.credentials.title': '자격 증명 필요',

  'session.drop.title': '놓아서 업로드',
  'session.drop.home': '파일이 홈 폴더로 업로드됩니다.',
  'session.drop.drive': '파일이 {name} 드라이브로 업로드됩니다.',

  'session.files.title': '파일',
  'session.files.refresh': '새로고침',
  'session.files.noFilesTitle': '파일 없음',
  'session.files.noFilesDescription':
    '이 연결은 파일을 공유하지 않습니다. 관리자가 SFTP 또는 공유 드라이브를 켤 수 있습니다.',
  'session.files.location': '위치',
  'session.files.folderBreadcrumbs': '폴더',
  'session.files.uploadPlaceholder': '이 폴더에 업로드',
  'session.files.transfersHeading': '전송',
  'session.files.largeDownloadTitle': '메모리를 통해 다운로드할까요?',
  'session.files.largeDownloadDescription':
    '이 브라우저는 다운로드를 디스크에 바로 저장할 수 없어 파일 전체({size})가 저장될 때까지 메모리에 보관됩니다. 이 크기에서는 탭이 느려지거나 종료될 수 있습니다. Chrome과 Edge에서는 받는 즉시 디스크에 기록합니다.',
  'session.files.largeDownloadAction': '계속 다운로드',
  'session.files.loadingFolder': '폴더 불러오는 중',
  'session.files.folderLoadError': '폴더를 열 수 없습니다',
  'session.files.emptyFolder': '이 폴더는 비어 있습니다',
  'session.files.downloadFile': '{name} 다운로드',
  'session.files.transferProgress': '{name} 진행률',
  'session.files.cancelTransfer': '{name} 취소',
  'session.files.ofTotal': '{transferred} / {total}',
  'session.files.uploading': '업로드 중 · {amount}',
  'session.files.downloading': '다운로드 중 · {amount}',
  'session.files.uploaded': '업로드됨 · {amount}',
  'session.files.downloaded': '다운로드됨 · {amount}',
  'session.files.cancelled': '취소됨',
  'session.files.failedWithError': '실패: {error}',
  'session.files.failed': '실패',

  'session.recording.heading': '녹화',
  'session.recording.alwaysDescription': '이 연결의 모든 세션은 시작부터 끝까지 녹화됩니다.',
  'session.recording.sinceDescription':
    '{time}부터 녹화 중입니다. 세션의 다른 참여자도 녹화 중임을 볼 수 있습니다.',
  'session.recording.stop': '녹화 중지',
  'session.recording.stoppedToast': '녹화를 중지했습니다. 녹화 메뉴에서 재생할 수 있습니다.',
  'session.recording.onDemandDescription':
    '중지할 때까지 이 세션을 녹화합니다. 녹화 메뉴에서 재생하고 다운로드할 수 있습니다.',
  'session.recording.start': '녹화 시작',
  'session.recording.startedToast': '녹화를 시작했습니다.',

  'session.sharing.heading': '공유',
  'session.sharing.nobodyConnected': '다른 참여자가 없습니다.',
  'session.sharing.connectedList': '연결됨',
  'session.sharing.linksList': '링크',
  'session.sharing.viewOnly': '보기 전용',
  'session.sharing.canControl': '제어 가능',
  'session.sharing.participantShadow': '관리자, 참관 중',
  'session.sharing.participantWatching': '링크로 보는 중',
  'session.sharing.participantControl': '세션 제어 가능',
  'session.sharing.until': '만료: {time}',
  'session.sharing.untilWithJoined': '만료: {time} · {joined}명 참여',
  'session.sharing.copyLink': '링크 복사',
  'session.sharing.revokeLink': '링크 해지',
  'session.sharing.copiedToast': '링크를 복사했습니다. molcajete에 로그인한 누구나 열 수 있습니다.',
  'session.sharing.copyManualToast': '이 링크를 복사하세요: {url}',
  'session.sharing.revokedToast': '링크를 해지했습니다. 이 링크로 참여한 사용자의 연결이 끊어졌습니다.',
  'session.sharing.peopleWithLink': '링크를 가진 사용자',
  'session.sharing.canWatch': '보기 가능',
  'session.sharing.canWatchAndControl': '보기 및 제어 가능',
  'session.sharing.expiresAfter': '링크 만료 시간',
  'session.sharing.expiresDescription': '연결을 끊으면 링크도 즉시 작동하지 않게 됩니다.',
  'session.sharing.createAndCopy': '링크 생성 및 복사',
  'session.sharing.duration15m': '15분',
  'session.sharing.duration1h': '1시간',
  'session.sharing.duration8h': '8시간',
  'session.sharing.duration24h': '24시간',
  'session.sharing.durationMinutes': '{minutes}분',

  'session.plugin.startFailedTitle': '플러그인 세션을 시작할 수 없습니다',
  'session.plugin.menuDescription':
    '이 세션은 외부 프로토콜 플러그인으로 실행되고 있습니다. 녹화 및 세션 공유는 플러그인이 지원하는 경우에만 제공됩니다.',
} as const satisfies Record<keyof typeof enSession, string>;
