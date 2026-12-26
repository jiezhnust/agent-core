import { router } from '@kit.ArkUI';
import { common } from '@kit.AbilityKit';
import { loadMemoryHistory } from 'libagent_bridge.so';
import { MemoryHistoryParams, MemoryChangeRecord, MemoryHistoryResult } from './AgentPageData';

@Entry
@Component
struct MemoryHistory {
  @State params: MemoryHistoryParams = { id: '', name: '', memoryId: '' };
  @State changes: MemoryChangeRecord[] = [];
  @State error: string = '';
  aboutToAppear(): void { this.params = router.getParams() as MemoryHistoryParams; }
  onPageShow(): void { this.refresh(); }
  private refresh(): void {
    this.error = '';
    try {
      const context = this.getUIContext().getHostContext() as common.UIAbilityContext;
      const result = JSON.parse(loadMemoryHistory(`${context.filesDir}/model.local.json`,
        this.params.id, this.params.memoryId)) as MemoryHistoryResult;
      if (!result.ok) { this.error = '历史读取失败，请重试'; this.changes = []; return; }
      this.changes = (result.changes ?? []).reverse();
    } catch (_) { this.error = '历史读取失败，请重试'; this.changes = []; }
  }
  private label(change: MemoryChangeRecord): string {
    if (change.before === null) { return '创建'; }
    return change.after === null ? '删除' : '更新';
  }
  private time(value: number): string {
    return new Date(value).toLocaleString();
  }
  build() {
    Stack() {
      Column() {}.width('100%').height('100%')
        .backgroundColor(this.params.id === 'yangming' ? '#F7F2E8' : '#FFFFFF')
        .expandSafeArea([SafeAreaType.SYSTEM], [SafeAreaEdge.TOP, SafeAreaEdge.BOTTOM])
      Column({ space: 24 }) {
        Row() {
          Button('‹ 记忆').id('memoryHistoryBack').fontSize(16).fontColor('#3B342B')
            .backgroundColor(Color.Transparent).height(44).onClick(() => { router.back(); })
          Blank()
        }.width('100%')
        Column({ space: 8 }) {
          Text('记忆历史').fontSize(28).fontWeight(FontWeight.Medium).fontColor('#3B342B')
          Text(`ID: ${this.params.memoryId}`).fontSize(12).fontColor('#878078').copyOption(CopyOptions.InApp)
        }.alignItems(HorizontalAlign.Start).width('100%')
        if (this.error) {
          Text(this.error).fontSize(16).fontColor('#A64B3D')
          Button('重试').height(44).onClick(() => { this.refresh(); })
        } else if (this.changes.length === 0) {
          Text('还没有历史记录').fontSize(16).fontColor('#878078').padding({ top: 32 })
        } else {
          Scroll() {
            Column({ space: 12 }) {
              ForEach(this.changes, (change: MemoryChangeRecord) => {
                Column({ space: 12 }) {
                  Row() {
                    Text(this.label(change)).fontSize(16).fontWeight(FontWeight.Medium).fontColor('#3B342B')
                    Blank()
                    Text(this.time(change.recorded_at_ms)).fontSize(12).fontColor('#878078')
                  }.width('100%')
                  if (change.before !== null) {
                    Text(`原来\n${change.before}`).fontSize(16).lineHeight(26).fontColor('#878078')
                      .copyOption(CopyOptions.InApp).width('100%')
                  }
                  if (change.after !== null) {
                    Text(`${change.before === null ? '内容' : '改为'}\n${change.after}`)
                      .fontSize(16).lineHeight(26).fontColor('#3B342B')
                      .copyOption(CopyOptions.InApp).width('100%')
                  }
                }.alignItems(HorizontalAlign.Start).width('100%').padding(20)
                  .backgroundColor(this.params.id === 'yangming' ? '#FCFAF6' : '#F6F7F8').borderRadius(16)
              })
            }.width('100%')
          }.layoutWeight(1).align(Alignment.TopStart).scrollBar(BarState.Off)
        }
      }.width('100%').height('100%').alignItems(HorizontalAlign.Start)
        .padding({ left: 24, right: 24, top: 8, bottom: 24 })
    }.width('100%').height('100%')
  }
}
