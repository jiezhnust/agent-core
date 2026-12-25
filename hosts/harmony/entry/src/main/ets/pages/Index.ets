import { chat, cancelChat, listAgents, loadHistory } from 'libagent_bridge.so';
import { common } from '@kit.AbilityKit';
import { KeyboardAvoidMode } from '@kit.ArkUI';
import { VoiceInput } from '../voice/VoiceInput';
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
            .fontSize(16).fontColor(this.message.failed ? '#A64B3D' : '#222222')
            .lineHeight(25).copyOption(CopyOptions.InApp)
        } else {
          ReplyMarkdown({ text: this.message.text, failed: this.message.failed })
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
      .padding({ left: 16, right: 16, top: 12, bottom: 12 })
      .constraintSize({ maxWidth: this.message.user ? '84%' : '100%' })
      .backgroundColor(this.message.user ? '#F2F3F4' : '#FFFFFF')
      .borderRadius(20)
    }
    .alignItems(VerticalAlign.Top)
    .justifyContent(this.message.user ? FlexAlign.End : FlexAlign.Start).width('100%')
  }

}

@Entry
@Component
struct Index {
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
    this.restoreHistory();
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
    Column() {
      Row() {
        if (this.agents[this.agentIndex]?.id === 'yangming') {
          Image($r('app.media.yangming_avatar')).width(32).height(32)
            .objectFit(ImageFit.Cover).borderRadius(16).margin({ right: 8 })
            .accessibilityText('阳明先生头像').id('agentAvatar')
        }
        Select(this.agents.map((agent: AgentChoice): SelectOption => ({ value: agent.name })))
          .selected(this.agentIndex).value(this.agents[this.agentIndex]?.name ?? '选择助手')
          .font({ size: 18, weight: FontWeight.Medium }).fontColor('#222222')
          .backgroundColor(Color.Transparent).enabled(!this.busy).id('agentSelector')
          .onSelect((index: number) => { this.switchAgent(index); })
        Blank()
        Text(this.stopRequested ? '正在停止…' : this.busy ? '正在回复…' : 'GLM-5.4').id('chatStatus')
          .fontSize(12).fontColor('#AAAAAA')
      }.height(56).padding({ left: 24, right: 24 }).width('100%')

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
          Text(this.agents[this.agentIndex]?.id === 'yangming' ? '此刻，你有什么心事？' : '有什么可以帮你？').fontSize(22).fontColor('#333333')
        }.width('100%').layoutWeight(1).justifyContent(FlexAlign.Center)
      } else {
        Scroll(this.scroller) {
          Column({ space: 20 }) {
            ForEach(this.messages, (message: ChatMessage) => {
              MessageBubble({ message: message, busy: this.busy,
                onReplyLayout: () => { this.scrollToLatest(); } })
            }, (message: ChatMessage) => `${message.id}`)
          }.width('100%').padding({ left: 16, right: 16, top: 24, bottom: 24 })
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
          Text(this.voiceError || `${this.voiceState} 再次点击麦克风结束`)
            .id('voiceStatus').fontSize(12).fontColor(this.voiceError ? '#A64B3D' : '#666B73')
            .width('100%').padding({ left: 12, right: 12 })
        }
        Row({ space: 8 }) {
          Button({ type: ButtonType.Circle }) {
            if (this.voiceState.length > 0) {
              Rect().width(12).height(12).radius(2).fill('#A64B3D')
            } else {
              Image($r('app.media.microphone')).width(22).height(22)
            }
          }.id('voiceInput').width(40).height(44).padding(0)
            .backgroundColor(Color.Transparent).enabled(!this.busy && this.historyError.length === 0)
            .accessibilityText(this.voiceState.length > 0 ? '结束语音输入' : '语音输入')
            .onClick(() => { this.dictate(); })
          TextArea({ text: this.input, placeholder: '发消息…' })
            .enabled(this.voiceState.length === 0).id('chatInput').layoutWeight(1).fontSize(16).fontColor('#222222')
            .placeholderColor('#878B92').backgroundColor(Color.Transparent)
            .constraintSize({ minHeight: 44, maxHeight: 144 })
            .borderRadius(0).padding({ top: 12, bottom: 12, left: 12, right: 4 })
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
                .fillColor(this.input.trim().length > 0 ? '#FFFFFF' : '#9A9DA3')
            }
          }
            .id('sendMessage').width(44).height(44).padding(0)
            .accessibilityText(this.busy ? '停止生成' : '发送消息')
            .backgroundColor(this.input.trim().length > 0 && !this.busy ? '#222222' : '#E9EBEE')
            .enabled(this.busy ? !this.stopRequested : this.input.trim().length > 0 && this.voiceState.length === 0 && this.historyError.length === 0)
            .onClick(() => { if (this.busy) { this.stop(); } else { this.send(); } })
        }
        .id('messageComposer').alignItems(VerticalAlign.Bottom).padding(6).width('100%')
        .backgroundColor('#F6F7F8').borderRadius(24)
        .border({ width: 1, color: this.inputFocused ? '#CDD1D8' : '#F0F1F3' })
      }
      .padding({ left: 16, right: 16, top: 8, bottom: 12 }).width('100%').backgroundColor('#FFFFFF')
    }.width('100%').height('100%').backgroundColor('#FFFFFF')
  }
}
