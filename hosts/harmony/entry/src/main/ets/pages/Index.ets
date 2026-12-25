import { chat } from 'libagent_bridge.so';
import { common } from '@kit.AbilityKit';
import { KeyboardAvoidMode } from '@kit.ArkUI';
import { ReplyMarkdown } from '../components/ReplyMarkdown';

interface ChatResult { ok: boolean; answer?: string; error?: string; }
@Observed
class ChatMessage {
  id: number;
  user: boolean;
  text: string;
  failed: boolean;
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
        if (this.message.text.length === 0 && this.busy) {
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
  @State input: string = '';
  @State messages: ChatMessage[] = [];
  @State busy: boolean = false;
  private nextId: number = 0;
  private scroller: Scroller = new Scroller();
  private followBottom: boolean = true;
  private userScrolling: boolean = false;
  private scrollPending: boolean = false;

  aboutToAppear(): void {
    this.getUIContext().setKeyboardAvoidMode(KeyboardAvoidMode.RESIZE);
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

  private updateReply(id: number, text: string, failed: boolean = false): void {
    const message = this.messages.find((item: ChatMessage) => item.id === id);
    if (message) {
      message.text = text;
      message.failed = failed;
    }
    this.scrollToLatest();
  }

  async send(): Promise<void> {
    const input = this.input.trim();
    if (this.busy || input.length === 0) { return; }
    this.getUIContext().getFocusController().clearFocus();
    this.busy = true;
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
        partial += text;
        this.updateReply(replyId, partial);
      })) as ChatResult;
      if (result.ok) {
        this.updateReply(replyId, result.answer ?? '');
      } else {
        this.updateReply(replyId, `${partial.length > 0 ? partial + '\n\n' : ''}回复未完成：${result.error ?? '请稍后重试'}`, true);
      }
    } catch (error) {
      this.updateReply(replyId, `${partial.length > 0 ? partial + '\n\n' : ''}连接出现问题，请稍后重试。`, true);
    } finally { this.busy = false; }
  }

  build() {
    Column() {
      Row() {
        Text('对话').fontSize(18).fontWeight(FontWeight.Medium).fontColor('#222222')
        Blank()
        Text(this.busy ? '正在回复…' : 'GLM-5.4').id('chatStatus')
          .fontSize(12).fontColor('#AAAAAA')
      }.height(56).padding({ left: 24, right: 24 }).width('100%')

      if (this.messages.length === 0) {
        Column() {
          Text('有什么可以帮你？').fontSize(22).fontColor('#333333')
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

      Column({ space: 8 }) {
        Row({ space: 12 }) {
          TextArea({ text: this.input, placeholder: '发消息…' })
            .id('chatInput').layoutWeight(1).fontSize(16).fontColor('#222222')
            .placeholderColor('#AAAAAA').backgroundColor(Color.Transparent)
            .constraintSize({ minHeight: 44, maxHeight: 112 })
            .padding({ top: 12, bottom: 12, left: 8, right: 0 })
            .onChange((value: string) => { this.input = value; })
          Button('↑', { type: ButtonType.Circle })
            .id('sendMessage').width(44).height(44).fontSize(24)
            .fontColor(this.input.trim().length > 0 && !this.busy ? '#FFFFFF' : '#BBBBBB')
            .backgroundColor(this.input.trim().length > 0 && !this.busy ? '#222222' : '#F2F3F4')
            .enabled(this.input.trim().length > 0 && !this.busy).onClick(() => { this.send(); })
        }
        .alignItems(VerticalAlign.Bottom).padding(8).width('100%')
        .backgroundColor('#FFFFFF').borderRadius(28).border({ width: 1, color: '#E9E9E9' })
      }
      .padding({ left: 16, right: 16, top: 8, bottom: 16 }).width('100%').backgroundColor('#FFFFFF')
    }.width('100%').height('100%').backgroundColor('#FFFFFF')
  }
}
