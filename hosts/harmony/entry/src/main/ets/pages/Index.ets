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

  async send(): Promise<void> {
    const input = this.input.trim();
    if (this.busy || input.length === 0) { return; }
    this.busy = true;
    this.input = '';
    this.history += `你：${input}\n`;
    this.status = 'Waiting for cloud model…';
    try {
      const context = getContext(this) as common.UIAbilityContext;
      const result = JSON.parse(await chat(`${context.filesDir}/model.local.json`, input)) as ChatResult;
      if (result.ok) {
        this.history += `助手：${result.answer ?? ''}\n\n`;
        this.status = 'Ready · same session';
      } else {
        this.history += `错误：${result.error ?? 'Unknown error'}\n\n`;
        this.status = 'Request failed · history retained';
      }
    } catch (error) {
      this.status = 'Native bridge failed';
    } finally {
      this.busy = false;
    }
  }

  build() {
    Column({ space: 16 }) {
      Text('Agent Core').fontSize(26).fontWeight(FontWeight.Bold)
      Text(this.status).id('chatStatus').fontSize(14)
      Scroll() {
        Text(this.history).id('chatHistory').fontSize(18).width('100%')
      }.layoutWeight(1).width('100%')
      TextInput({ text: this.input, placeholder: 'Message' })
        .id('chatInput').onChange((value: string) => { this.input = value; })
        .enabled(!this.busy)
      Button(this.busy ? 'Waiting…' : 'Send').id('sendMessage')
        .enabled(!this.busy).onClick(() => { this.send(); })
    }.padding(24).width('100%').height('100%')
  }
}