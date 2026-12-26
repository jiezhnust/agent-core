import { router } from '@kit.ArkUI';
import { common } from '@kit.AbilityKit';
import { loadMemories } from 'libagent_bridge.so';
import { AgentPageParams, MemoryRecord, MemoryListResult } from './AgentPageData';

@Entry
@Component
struct AgentMemory {
  @State agent: AgentPageParams = { id: '', name: '' };
  @State memories: MemoryRecord[] = [];
  @State error: string = '';
  aboutToAppear(): void { this.agent = router.getParams() as AgentPageParams; }
  onPageShow(): void { this.refresh(); }
  private refresh(): void {
    this.error = '';
    try {
      const context = this.getUIContext().getHostContext() as common.UIAbilityContext;
      const result = JSON.parse(loadMemories(`${context.filesDir}/model.local.json`, this.agent.id)) as MemoryListResult;
      if (!result.ok) { this.error = '记忆读取失败，请重试'; this.memories = []; return; }
      this.memories = result.memories ?? [];
    } catch (_) { this.error = '记忆读取失败，请重试'; this.memories = []; }
  }
  build() {
    Stack() {
      Column() {}.width('100%').height('100%')
        .backgroundColor(this.agent.id === 'yangming' ? '#F7F2E8' : '#FFFFFF')
        .expandSafeArea([SafeAreaType.SYSTEM], [SafeAreaEdge.TOP, SafeAreaEdge.BOTTOM])
      Column({ space: 24 }) {
        Row() {
          Button(`‹ ${this.agent.name}`).id('memoryBack').fontSize(16).fontColor('#3B342B')
            .backgroundColor(Color.Transparent).height(44).onClick(() => { router.back(); })
          Blank()
        }.width('100%')
        Text('记忆').fontSize(28).fontWeight(FontWeight.Medium).fontColor('#3B342B').width('100%')
        if (this.error) {
          Text(this.error).fontSize(16).fontColor('#A64B3D')
          Button('重试').id('retryMemories').height(44).onClick(() => { this.refresh(); })
        } else if (this.memories.length === 0) {
          Text('还没有保存的记忆').id('emptyMemories').fontSize(16).fontColor('#878078')
            .width('100%').padding({ top: 32 })
        } else {
          Scroll() {
            Column({ space: 12 }) {
              ForEach(this.memories, (memory: MemoryRecord) => {
                Column({ space: 8 }) {
                  Text(memory.content).id(`memory-${memory.id}`).fontSize(17).lineHeight(28)
                    .fontColor('#3B342B').copyOption(CopyOptions.InApp).width('100%')
                  Text(`ID: ${memory.id}   ·   查看历史 ›`).id(`memory-id-${memory.id}`).fontSize(12)
                    .fontColor('#878078').copyOption(CopyOptions.InApp).width('100%')
                }.alignItems(HorizontalAlign.Start).width('100%').padding(20)
                  .backgroundColor(this.agent.id === 'yangming' ? '#FCFAF6' : '#F6F7F8').borderRadius(16)
                  .onClick(() => {
                    router.pushUrl({ url: 'pages/MemoryHistory', params: {
                      id: this.agent.id, name: this.agent.name, memoryId: memory.id
                    } });
                  })
              }, (memory: MemoryRecord) => memory.id)
            }.width('100%')
          }.layoutWeight(1).align(Alignment.TopStart).scrollBar(BarState.Off)
        }
      }.width('100%').height('100%').alignItems(HorizontalAlign.Start)
        .padding({ left: 24, right: 24, top: 8, bottom: 24 })
    }.width('100%').height('100%')
  }
}
