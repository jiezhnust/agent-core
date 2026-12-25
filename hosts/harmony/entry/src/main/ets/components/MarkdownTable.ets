import { Tokens } from '@lidary/markdown';

/** Explicit column widths avoid the renderer's first column filling the viewport. */
@ComponentV2
export struct MarkdownTable {
  @Param immersive: boolean = false;
  @Param @Require table: Tokens.Table;

  private columnWidth(index: number): number {
    let length = this.table.header[index].text.length;
    this.table.rows.forEach((row: Tokens.TableCell[]) => {
      length = Math.max(length, row[index]?.text.length ?? 0);
    });
    return Math.min(240, Math.max(96, length * 9 + 24));
  }

  private tableWidth(): number {
    return this.table.header.reduce((width: number, _: Tokens.TableCell, index: number) =>
      width + this.columnWidth(index), 0);
  }

  @Builder
  cells(row: Tokens.TableCell[], header: boolean) {
    Row() {
      ForEach(row, (cell: Tokens.TableCell, index: number) => {
        Text(cell.text).fontSize(16).fontColor(this.immersive ? '#3B342B' : '#222222')
          .fontWeight(header ? FontWeight.Medium : FontWeight.Normal)
          .textAlign(cell.align === 'right' ? TextAlign.End :
            cell.align === 'center' ? TextAlign.Center : TextAlign.Start)
          .copyOption(CopyOptions.InApp).padding(12).width(this.columnWidth(index))
      })
    }.width(this.tableWidth()).constraintSize({ minHeight: 44 })
    .backgroundColor(this.immersive ? (header ? '#EEE5D7' : '#F7F2E8') : (header ? '#F5F5F5' : '#FFFFFF'))
    .border({ width: { bottom: 1 }, color: this.immersive ? '#E4D8C7' : '#E9E9E9' })
  }

  build() {
    Scroll() {
      Column() {
        this.cells(this.table.header, true)
        ForEach(this.table.rows, (row: Tokens.TableCell[]) => { this.cells(row, false) })
      }.width(this.tableWidth()).alignItems(HorizontalAlign.Start)
    }.width('100%').scrollable(ScrollDirection.Horizontal).scrollBar(BarState.Auto)
  }
}
