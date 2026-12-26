import { router } from '@kit.ArkUI';
import { common } from '@kit.AbilityKit';
import { loadMemories } from 'libagent_bridge.so';
import { AgentPageParams, MemoryRecord, MemoryListResult } from './AgentPageData';

@Entry
@Component
struct AgentDetails {
  @State agent: AgentPageParams = { id: '', name: '' };
  @State count: number = 0;
  @State failed: boolean = false;
  aboutToAppear(): void { this.agent = router.getParams() as AgentPageParams; }
  onPageShow(): void {
    try {
      const context = this.getUIContext().getHostContext() as common.UIAbilityContext;
      const result = JSON.parse(loadMemories(`${context.filesDir}/model.local.json`, this.agent.id)) as MemoryListResult;
      this.failed = !result.ok;
      this.count = result.memories?.length ?? 0;
    } catch (_) { this.failed = true; }
  }
  build() {
    Stack() {
      Column() {}.width('100%').height('100%')
        .backgroundColor(this.agent.id === 'yangming' ? '#F7F2E8' : '#FFFFFF')
        .expandSafeArea([SafeAreaType.SYSTEM], [SafeAreaEdge.TOP, SafeAreaEdge.BOTTOM])
      Column({ space: 24 }) {
        Row() {
          Button('‹ 返回').id('detailsBack').fontSize(16).fontColor('#3B342B')
            .backgroundColor(Color.Transparent).height(44).onClick(() => { router.back(); })
          Blank()
        }.width('100%')
        Column({ space: 16 }) {
          Image(this.agent.id === 'yangming' ? $r('app.media.yangming_avatar') : $r('app.media.agent_icon'))
            .width(80).height(80).borderRadius(40).objectFit(ImageFit.Cover)
          Text(this.agent.name).fontSize(24).fontWeight(FontWeight.Medium).fontColor('#3B342B')
          Text(this.agent.id === 'yangming' ? '以阳明心学为基础的对话导师' : '陪你思考，帮你完成日常任务')
            .fontSize(14).fontColor('#878078').textAlign(TextAlign.Center)
        }.width('100%').padding({ top: 24, bottom: 32 })
        Button() {
          Row() {
            Text('记忆').fontSize(16).fontColor('#3B342B')
            Blank()
            Text(this.failed ? '查看' : `${this.count} 条`).fontSize(14).fontColor('#878078')
            Text('›').fontSize(24).fontColor('#878078').margin({ left: 12 })
          }.width('100%').padding(20)
        }.id('openMemories').width('100%').borderRadius(16)
          .backgroundColor(this.agent.id === 'yangming' ? '#FCFAF6' : '#F6F7F8')
          .onClick(() => { router.pushUrl({ url: 'pages/AgentMemory', params: this.agent }); })
        Blank()
      }.width('100%').height('100%').padding({ left: 24, right: 24, top: 8, bottom: 24 })
    }.width('100%').height('100%')
  }
}
