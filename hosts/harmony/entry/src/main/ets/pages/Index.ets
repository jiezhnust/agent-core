import { chat } from 'libagent_bridge.so';
import { common } from '@kit.AbilityKit';

interface ChatResult {
  ok: boolean;
  answer?: string;
  error?: string;
}

@Entry
@Component
struct Index {
  @State input: string = '你好，请简短介绍你自己。';
  @State history: string = '';
  @State status: string = 'Cloud model · GLM-5.4';
  @State busy: boolean = false;
  @State partial: string = '';
  @State chunks: number = 0;

  async send(): Promise<void> {
    const input = this.input.trim();
    if (this.busy || input.length === 0) { return; }
    this.busy = true;
    this.partial = '';
    this.chunks = 0;
    this.input = '';
    this.history += `你：${input}\n`;
    this.status = 'Waiting for cloud model…';
    try {
      const context = this.getUIContext().getHostContext() as common.UIAbilityContext;
      const result = JSON.parse(await chat(`${context.filesDir}/model.local.json`, input, (text: string) => {
        this.partial += text;
        this.chunks += 1;
        this.status = `Streaming · ${this.chunks} chunks`;
      })) as ChatResult;
      if (result.ok) {
        this.history += `助手：${result.answer ?? ''}\n\n`;
        this.status = `Ready · ${this.chunks} chunks · same session`;
      } else {
        if (this.partial.length > 0) { this.history += `助手（未完成）：${this.partial}\n`; }
        this.history += `错误：${result.error ?? 'Unknown error'}\n\n`;
        this.status = 'Request failed · history retained';
      }
    } catch (error) {
      if (this.partial.length > 0) { this.history += `助手（未完成）：${this.partial}\n`; }
      this.status = 'Native bridge failed';
    } finally {
      this.partial = '';
      this.busy = false;
    }
  }

  build() {
    Column({ space: 16 }) {
      Text('Agent Core').fontSize(26).fontWeight(FontWeight.Bold)
      Text(this.status).id('chatStatus').fontSize(14)
      Scroll() {
        Text(this.history + (this.partial.length > 0 ? `助手：${this.partial}` : ''))
          .id('chatHistory').fontSize(18).width('100%')
      }.layoutWeight(1).width('100%')
      TextInput({ text: this.input, placeholder: 'Message' })
        .id('chatInput').onChange((value: string) => { this.input = value; })
        .enabled(!this.busy)
      Button(this.busy ? 'Waiting…' : 'Send').id('sendMessage')
        .enabled(!this.busy).onClick(() => { this.send(); })
    }.padding(24).width('100%').height('100%')
  }
}
