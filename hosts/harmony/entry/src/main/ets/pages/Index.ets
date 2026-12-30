import { router } from '@kit.ArkUI';
import { chat, cancelChat, listAgents, loadHistory } from 'libagent_bridge.so';
import { common } from '@kit.AbilityKit';
import { window, KeyboardAvoidMode } from '@kit.ArkUI';
import { VoiceInput } from '../voice/VoiceInput';
import { PhoneTunnel } from '../device/PhoneTunnel';
import { ReplyMarkdown } from '../components/ReplyMarkdown';

interface ChatResult { ok: boolean; cancelled?: boolean; answer?: string; error?: string; }
interface StoredMessage { user: boolean; text: string; }
interface HistoryResult { ok: boolean; messages?: StoredMessage[]; error?: string; }
interface AgentChoice { id: string; name: string; }

@Observed
class ChatMessage {
  id: number;
  user: boolean;
  text: string;
  failed: boolean;
  stopped: boolean = false;
  constructor(id: number, user: boolean, text: string, failed: boolean = false) {
    this.id = id;
    this.user = user;
    this.text = text;
    this.failed = failed;
  }
}

@Component
struct MessageBubble {
  @ObjectLink message: ChatMessage;
  @Prop busy: boolean = false;
  @Prop immersive: boolean = false;
  onReplyLayout: () => void = () => {};
  build() {
    Row({ space: 8 }) {
      Column({ space: 8 }) {
        if (this.message.text.length === 0 && this.busy && !this.message.stopped) {
          Row({ space: 8 }) {
            LoadingProgress().width(16).height(16).color('#999999')
            Text('正在思考…').fontSize(14).fontColor('#999999')
          }.height(24)
        } else if (this.message.user) {
          Text(this.message.text).id(`message-${this.message.id}`)
            .fontSize(this.immersive ? 17 : 16).fontColor(this.message.failed ? '#A64B3D' : this.immersive ? '#3B342B' : '#222222')
            .lineHeight(this.immersive ? 30 : 25).copyOption(CopyOptions.InApp)
        } else {
          ReplyMarkdown({ text: this.message.text, failed: this.message.failed, immersive: this.immersive })
            .id(`message-${this.message.id}`).width('100%')
            .onAreaChange((oldArea: Area, newArea: Area) => {
              if (oldArea.height !== newArea.height) { this.onReplyLayout(); }
            })
        }
        if (this.message.stopped) {
          Text('已停止').id(`reply-status-${this.message.id}`).fontSize(12).fontColor('#878B92')
        }
      }
      .alignItems(HorizontalAlign.Start)
      .padding({ left: this.immersive && !this.message.user ? 4 : 16, right: this.immersive && !this.message.user ? 4 : 16, top: this.immersive ? 16 : 12, bottom: this.immersive ? 16 : 12 })
      .constraintSize({ maxWidth: this.message.user ? '84%' : '100%' })
      .backgroundColor(this.immersive ? (this.message.user ? '#EBE2D4' : '#F7F2E8') : (this.message.user ? '#F2F3F4' : '#FFFFFF'))
      .borderRadius(20)
    }
    .alignItems(VerticalAlign.Top)
    .justifyContent(this.message.user ? FlexAlign.End : FlexAlign.Start).width('100%')
  }

}

@Component
struct VoiceActivity {
  @Prop immersive: boolean = false;
  @State expanded: boolean = false;
  private timer: number = -1;

  aboutToAppear(): void {
    this.timer = setTimeout(() => { this.expanded = true; }, 30);
  }

  aboutToDisappear(): void {
    if (this.timer !== -1) { clearTimeout(this.timer); }
  }

  build() {
    Row({ space: 3 }) {
      Rect().width(3).height(this.expanded ? 16 : 8).radius(2)
        .fill(this.immersive ? '#71675A' : '#626B76')
        .animation({ duration: 520, iterations: -1, playMode: PlayMode.Alternate, curve: Curve.EaseInOut })
      Rect().width(3).height(this.expanded ? 10 : 22).radius(2)
        .fill(this.immersive ? '#71675A' : '#626B76')
        .animation({ duration: 640, iterations: -1, playMode: PlayMode.Alternate, curve: Curve.EaseInOut })
      Rect().width(3).height(this.expanded ? 20 : 10).radius(2)
        .fill(this.immersive ? '#71675A' : '#626B76')
        .animation({ duration: 580, iterations: -1, playMode: PlayMode.Alternate, curve: Curve.EaseInOut })
    }.width(24).height(24).justifyContent(FlexAlign.Center).alignItems(VerticalAlign.Center)
  }
}

@Entry
@Component
struct Index {
  @State sidebarOpen: boolean = false;
  @State immersive: boolean = false;
  @State voiceState: string = '';
  @State voiceError: string = '';
  private voicePrefix: string = '';
  private voice?: VoiceInput;
  private onVoiceBackground: () => void = () => { this.voice?.cancel(); };
  @State historyError: string = '';
  @State agentIndex: number = 0;
  @State agents: AgentChoice[] = [];
  private conversations: Map<string, ChatMessage[]> = new Map<string, ChatMessage[]>();
  @State input: string = '';
  @State messages: ChatMessage[] = [];
  @State busy: boolean = false;
  @State inputFocused: boolean = false;
  @State stopRequested: boolean = false;
  private nextId: number = 0;
  private scroller: Scroller = new Scroller();
  private followBottom: boolean = true;
  private userScrolling: boolean = false;
  private scrollPending: boolean = false;

  aboutToAppear(): void {
    this.getUIContext().setKeyboardAvoidMode(KeyboardAvoidMode.RESIZE);
    this.agents = JSON.parse(listAgents()) as AgentChoice[];
    const defaultIndex = this.agents.findIndex((agent: AgentChoice) => agent.id === 'yangming');
    this.agentIndex = defaultIndex >= 0 ? defaultIndex : 0;
    this.restoreHistory();
    this.applyTheme();
    this.voice = new VoiceInput((text: string) => { this.input = this.voicePrefix + text; },
      (state: string) => { this.voiceState = state; }, (message: string) => { this.voiceError = message; });
    const context = this.getUIContext().getHostContext() as common.UIAbilityContext;
    context.eventHub.on('voiceBackground', this.onVoiceBackground);
  }

  aboutToDisappear(): void {
    this.voice?.cancel();
    const context = this.getUIContext().getHostContext() as common.UIAbilityContext;
    context.eventHub.off('voiceBackground', this.onVoiceBackground);
  }

  onPageHide(): void { this.voice?.cancel(); }

  onBackPress(): boolean {
    if (!this.sidebarOpen) { return false; }
    this.showSidebar(false);
    return true;
  }

  private showSidebar(open: boolean): void {
    if (open) {
      this.voice?.cancel();
      this.getUIContext().getFocusController().clearFocus();
    }
    this.getUIContext().animateTo({ duration: 220, curve: Curve.EaseOut }, () => {
      this.sidebarOpen = open;
    });
  }

  @Builder
  agentPortrait(id: string, size: number) {
    Image(id === 'yangming' ? $r('app.media.yangming_avatar') : $r('app.media.agent_icon'))
      .width(size).height(size).objectFit(ImageFit.Cover).borderRadius(size / 2)
  }

  @Builder
  sidebar() {
    Column({ space: 24 }) {
      Row() {
        Text('助手').fontSize(22).fontWeight(FontWeight.Medium)
          .fontColor(this.immersive ? '#3B342B' : '#222222')
        Blank()
        Button('×').width(44).height(44).fontSize(24)
          .fontColor(this.immersive ? '#8B7963' : '#666666').backgroundColor(Color.Transparent)
          .accessibilityText('关闭侧栏').id('closeSidebar').onClick(() => { this.showSidebar(false); })
      }.width('100%')
      Scroll() {
        Column({ space: 8 }) {
          ForEach(this.agents, (agent: AgentChoice, index: number) => {
            Row() {
            Button() {
              Row({ space: 12 }) {
                this.agentPortrait(agent.id, 44)
                Text(agent.name).fontSize(16).fontColor(this.immersive ? '#3B342B' : '#222222')
                Blank()
                if (index === this.agentIndex) {
                  Text('✓').fontSize(16).fontColor(this.immersive ? '#8C6747' : '#444444')
                }
              }.width('100%').padding(12)
            }.id(`sidebar-agent-${agent.id}`).layoutWeight(1).borderRadius(16)
              .backgroundColor(index === this.agentIndex ? (this.immersive ? '#EBE2D4' : '#F0F1F3') : Color.Transparent)
              .enabled(!this.busy).accessibilityText(`${agent.name}${index === this.agentIndex ? '，当前助手' : ''}`)
              .onClick(() => { this.switchAgent(index); this.showSidebar(false); })
            Button({ type: ButtonType.Normal }) {
              Image($r('app.media.agent_info')).width(24).height(24).objectFit(ImageFit.Contain)
            }.id(`agent-details-${agent.id}`).width(44).height(44).padding(0)
              .backgroundColor(Color.Transparent)
              .accessibilityText(`${agent.name}详情`)
              .onClick(() => {
                this.showSidebar(false);
                router.pushUrl({ url: 'pages/AgentDetails', params: { id: agent.id, name: agent.name } });
              })
            }.width('100%')
          }, (agent: AgentChoice) => agent.id)
        }.width('100%')
      }.layoutWeight(1).align(Alignment.TopStart).scrollBar(BarState.Off)
    }.padding({ left: 16, right: 16, top: 16, bottom: 24 })
      .width('82%').constraintSize({ maxWidth: 320 }).height('100%')
      .backgroundColor(this.immersive ? '#F7F2E8' : '#FFFFFF')
      .id('agentSidebar').transition(TransitionEffect.move(TransitionEdge.START))
      .gesture(PanGesture({ direction: PanDirection.Left, distance: 32 })
        .onActionEnd(() => { this.showSidebar(false); }))
  }

  private applyTheme(): void {
    this.immersive = this.agents[this.agentIndex]?.id === 'yangming';
    const background = this.immersive ? '#F7F2E8' : '#FFFFFF';
    const context = this.getUIContext().getHostContext() as common.UIAbilityContext;
    window.getLastWindow(context).then((mainWindow: window.Window) => {
      return mainWindow.setWindowSystemBarProperties({ statusBarColor: background,
        navigationBarColor: background, statusBarContentColor: '#3B342B', navigationBarContentColor: '#3B342B' });
    }).catch(() => {});
  }

  private dictate(): void {
    if (this.busy) { return; }
    if (this.voiceState.length > 0) { this.voice?.finish(); return; }
    this.voiceError = '';
    this.voicePrefix = this.input;
    this.getUIContext().getFocusController().clearFocus();
    const context = this.getUIContext().getHostContext() as common.UIAbilityContext;
    this.voice?.start(context);
  }

  private restoreHistory(): void {
    this.historyError = '';
    const id = this.agents[this.agentIndex]?.id;
    if (!id) { return; }
    const cached = this.conversations.get(id);
    if (cached) { this.messages = cached; return; }
    try {
      const context = this.getUIContext().getHostContext() as common.UIAbilityContext;
      const result = JSON.parse(loadHistory(`${context.filesDir}/model.local.json`, id)) as HistoryResult;
      if (!result.ok) { this.historyError = result.error ?? '历史记录读取失败'; this.messages = []; return; }
      this.messages = (result.messages ?? []).map((item: StoredMessage): ChatMessage =>
        new ChatMessage(++this.nextId, item.user, item.text));
      this.conversations.set(id, this.messages);
    } catch (_) { this.messages = []; this.historyError = '历史记录读取失败'; }
    this.scrollToLatest();
  }

  private scrollToLatest(): void {
    if (!this.followBottom || this.scrollPending) { return; }
    this.scrollPending = true;
    setTimeout(() => {
      this.scrollPending = false;
      // A drag may have started after this layout update was queued.
      if (this.followBottom) { this.scroller.scrollEdge(Edge.Bottom); }
    }, 0);
  }

  private updateReply(id: number, text: string, failed: boolean = false, stopped: boolean = false): void {
    const message = this.messages.find((item: ChatMessage) => item.id === id);
    if (message) {
      message.text = text;
      message.failed = failed;
      message.stopped = stopped;
    }
    this.scrollToLatest();
  }

  private switchAgent(index: number): void {
    if (this.busy || index === this.agentIndex || index < 0 || index >= this.agents.length) { return; }
    this.voice?.cancel();
    this.voiceError = '';
    this.getUIContext().getFocusController().clearFocus();
    if (!this.historyError) { this.conversations.set(this.agents[this.agentIndex].id, this.messages); }
    this.agentIndex = index;
    this.applyTheme();
    this.restoreHistory();
    this.input = '';
    this.followBottom = true;
    this.scrollToLatest();
  }

  private stop(): void {
    if (!this.busy || this.stopRequested) { return; }
    this.stopRequested = true;
    cancelChat();
  }

  async send(): Promise<void> {
    const input = this.input.trim();
    if (this.busy || this.voiceState.length > 0 || this.historyError.length > 0 || input.length === 0) { return; }
    this.getUIContext().getFocusController().clearFocus();
    this.busy = true;
    this.stopRequested = false;
    this.followBottom = true;
    this.input = '';
    const userId = ++this.nextId;
    const replyId = ++this.nextId;
    this.messages = [...this.messages,
      new ChatMessage(userId, true, input),
      new ChatMessage(replyId, false, '')];
    this.scrollToLatest();
    let partial = '';
    try {
      const context = this.getUIContext().getHostContext() as common.UIAbilityContext;
      await PhoneTunnel.shared.prepareTask(context);
      const result = JSON.parse(await chat(`${context.filesDir}/model.local.json`, input, (text: string) => {
        if (this.stopRequested) { return; }
        partial += text;
        this.updateReply(replyId, partial);
      }, this.agents[this.agentIndex].id)) as ChatResult;
      if (result.ok) {
        this.updateReply(replyId, result.answer ?? '');
      } else if (result.cancelled) {
        this.updateReply(replyId, partial, false, true);
      } else {
        this.updateReply(replyId, `${partial.length > 0 ? partial + '\n\n' : ''}回复未完成：${result.error ?? '请稍后重试'}`, true);
      }
    } catch (error) {
      this.updateReply(replyId, `${partial.length > 0 ? partial + '\n\n' : ''}连接出现问题，请稍后重试。`, true);
    } finally { this.busy = false; this.stopRequested = false; }
  }

  build() {
    Stack() {
      // Extend only the backdrop; keep controls above the system gesture area.
      Column() {}
        .width('100%').height('100%')
        .backgroundColor(this.immersive ? '#F7F2E8' : '#FFFFFF')
        .expandSafeArea([SafeAreaType.SYSTEM], [SafeAreaEdge.TOP, SafeAreaEdge.BOTTOM])
      Column() {
        Row() {
          Button() {
            Row({ space: 12 }) {
              // Read observed state here: primitive @Builder arguments can retain the old image.
              if (this.immersive) {
                Image($r('app.media.yangming_avatar')).width(32).height(32)
                  .objectFit(ImageFit.Cover).borderRadius(16).id('headerYangmingAvatar')
                  .accessibilityText('阳明先生头像')
              } else {
                Image($r('app.media.agent_icon')).width(32).height(32)
                  .objectFit(ImageFit.Cover).borderRadius(16).id('headerAssistantAvatar')
                  .accessibilityText('通用助手头像')
              }
              Text(this.agents[this.agentIndex]?.name ?? '选择助手').fontSize(18).fontWeight(FontWeight.Medium)
                .fontColor(this.immersive ? '#3B342B' : '#222222')
            }.height(44)
          }.backgroundColor(Color.Transparent).padding(0).id('openSidebar')
            .accessibilityText('打开助手侧栏').onClick(() => { this.showSidebar(true); })
          Blank()
          Text(this.stopRequested ? '正在停止…' : this.busy ? '正在回复…' : '').id('chatStatus')
            .fontSize(12).fontColor('#AAAAAA')
        }.height(this.immersive ? 68 : 56).padding({ left: 24, right: 24 }).width('100%')
          .border({ width: { bottom: this.immersive ? 1 : 0 }, color: '#E7DDCD' })

        if (this.historyError.length > 0) {
          Text(`历史记录未能恢复：${this.historyError}`).fontSize(14).fontColor('#A64B3D').padding(16)
        }
        if (this.messages.length === 0) {
          Column({ space: 20 }) {
            if (this.agents[this.agentIndex]?.id === 'yangming') {
              Image($r('app.media.yangming_avatar')).width(80).height(80)
                .objectFit(ImageFit.Cover).borderRadius(40)
                .accessibilityText('阳明先生头像').id('agentWelcomeAvatar')
            }
            Text(this.agents[this.agentIndex]?.id === 'yangming' ? '此刻，你有什么心事？' : '有什么可以帮你？').fontSize(22).fontColor(this.immersive ? '#3B342B' : '#333333')
            if (this.immersive) {
              Text('一事一念，慢慢说。').fontSize(14).fontColor('#8B7963')
            }
          }.width('100%').layoutWeight(1).justifyContent(FlexAlign.Center)
        } else {
          Scroll(this.scroller) {
            Column({ space: this.immersive ? 32 : 20 }) {
              ForEach(this.messages, (message: ChatMessage) => {
                MessageBubble({ message: message, busy: this.busy, immersive: this.immersive,
                  onReplyLayout: () => { this.scrollToLatest(); } })
              }, (message: ChatMessage) => `${message.id}`)
            }.width('100%').padding({ left: this.immersive ? 24 : 16, right: this.immersive ? 24 : 16, top: this.immersive ? 32 : 24, bottom: 24 })
          }
          .id('chatHistory').layoutWeight(1).width('100%').scrollBar(BarState.Off)
          .onAreaChange((oldArea: Area, newArea: Area) => {
            // RESIZE changes the viewport; follow the bottom after layout settles.
            if (oldArea.height !== newArea.height || oldArea.width !== newArea.width) {
              this.scrollToLatest();
            }
          })
          .onWillScroll((_x: number, _y: number, _state: ScrollState, source: ScrollSource) => {
            if (source === ScrollSource.DRAG || source === ScrollSource.FLING ||
                source === ScrollSource.OTHER_USER_INPUT || source === ScrollSource.SCROLL_BAR ||
                source === ScrollSource.SCROLL_BAR_FLING) {
              this.userScrolling = true;
              this.followBottom = false;
            }
          })
          .onScrollStop(() => {
            // Programmatic scrolling and keyboard resizing must not change intent.
            if (this.userScrolling) {
              this.followBottom = this.scroller.isAtEnd();
              this.userScrolling = false;
            }
          })
        }

        Column({ space: 6 }) {
          if (this.voiceState.length > 0 || this.voiceError.length > 0) {
            Text(this.voiceError || this.voiceState)
              .id('voiceStatus').fontSize(12).fontColor(this.voiceError ? '#A64B3D' : '#666B73')
              .width('100%').padding({ left: 12, right: 12 })
          }
          Row({ space: 4 }) {
            Button({ type: ButtonType.Circle }) {
              if (this.voiceState.length > 0) {
                if (this.voiceState.startsWith('正在聆听')) {
                  VoiceActivity({ immersive: this.immersive })
                } else {
                  LoadingProgress().width(22).height(22).color(this.immersive ? '#71675A' : '#626B76')
                }
              } else {
                Image(this.immersive ? $r('app.media.microphone_ink') : $r('app.media.microphone')).width(22).height(22)
              }
            }.id('voiceInput').width(48).height(48).padding(0)
              .backgroundColor(Color.Transparent).enabled(!this.busy && this.historyError.length === 0)
              .accessibilityText(this.voiceState.length > 0 ? '结束语音输入' : '语音输入')
              .onClick(() => { this.dictate(); })
            TextArea({ text: this.input, placeholder: this.immersive ? '说说此刻的心事…' : '发消息…' })
              .enabled(this.voiceState.length === 0).id('chatInput').layoutWeight(1).fontSize(16).fontColor(this.immersive ? '#3B342B' : '#222222')
              .placeholderColor(this.immersive ? '#8A8780' : '#878B92').backgroundColor(Color.Transparent)
              .lineHeight(24).constraintSize({ minHeight: 48, maxHeight: 144 })
              .borderRadius(0).padding({ top: 12, bottom: 12, left: 0, right: 0 })
              .enterKeyType(EnterKeyType.NEW_LINE)
              .onFocus(() => { this.inputFocused = true; })
              .onBlur(() => { this.inputFocused = false; })
              .onChange((value: string) => { this.input = value; })
            Button({ type: ButtonType.Circle }) {
              if (this.busy) {
                if (this.stopRequested) {
                  LoadingProgress().width(20).height(20).color('#878B92')
                } else {
                  Rect().width(14).height(14).radius(3).fill('#222222')
                }
              } else {
                Image($r('app.media.send_arrow')).width(22).height(22)
                  .fillColor(this.input.trim().length > 0 ? '#FFFFFF' : (this.immersive ? '#89857D' : '#9A9DA3'))
              }
            }
              .id('sendMessage').width(48).height(48).padding(0)
              .accessibilityText(this.busy ? '停止生成' : '发送消息')
              .backgroundColor(this.input.trim().length > 0 && !this.busy ? (this.immersive ? '#3B342B' : '#222222') : (this.immersive ? '#EEECE7' : '#E9EBEE'))
              .enabled(this.busy ? !this.stopRequested : this.input.trim().length > 0 && this.voiceState.length === 0 && this.historyError.length === 0)
              .onClick(() => { if (this.busy) { this.stop(); } else { this.send(); } })
          }
          .id('messageComposer').alignItems(VerticalAlign.Center).padding(4).width('100%')
          .backgroundColor(this.immersive ? '#FCFAF6' : '#F6F7F8').borderRadius(28)
          .border({ width: 1, color: this.immersive ? (this.inputFocused ? '#AAA49A' : '#DEDAD2') : (this.inputFocused ? '#CDD1D8' : '#F0F1F3') })
        }
        .padding({ left: 16, right: 16, top: 8, bottom: 12 }).width('100%').backgroundColor(this.immersive ? '#F7F2E8' : '#FFFFFF')
      }.width('100%').height('100%')
      if (!this.sidebarOpen) {
        // Reserve only a narrow edge so normal chat scrolling remains unchanged.
        Column() {}.width(24).height('100%').backgroundColor(Color.Transparent)
          .id('sidebarEdge').gesture(PanGesture({ direction: PanDirection.Right, distance: 32 })
            .onActionEnd(() => { this.showSidebar(true); }))
      }
      if (this.sidebarOpen) {
        Column() {}.width('100%').height('100%').backgroundColor('#55000000')
          .id('sidebarScrim').onClick(() => { this.showSidebar(false); })
          .transition(TransitionEffect.OPACITY)
          .gesture(PanGesture({ direction: PanDirection.Left, distance: 32 })
            .onActionEnd(() => { this.showSidebar(false); }))
        this.sidebar()
      }
    }.width('100%').height('100%').alignContent(Alignment.Start)
  }
}
