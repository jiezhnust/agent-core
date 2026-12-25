import { lexer, Markdown, MarkdownOptions, Token, Tokens } from '@lidary/markdown';
import { LengthMetrics } from '@kit.ArkUI';
import { MarkdownTable } from './MarkdownTable';

/** Presentation only: the original Markdown stays in the core session. */
@ComponentV2
export struct ReplyMarkdown {
  @Param text: string = '';
  @Param failed: boolean = false;
  @Local tokens: Token[] = [];
  @Local parseFailed: boolean = false;
  private options: MarkdownOptions = {
    darkMode: false,
    lineSpace: 10,
    inlineLineSpace: LengthMetrics.vp(7),
    theme: {
      backgroundColor: '#FFFFFF',
      fontStyle: { fontSize: 16, fontColor: '#222222' },
      paragraphStyle: { fontSize: 16, fontColor: '#222222' },
      headingStyle: [
        { fontSize: 24, fontWeight: FontWeight.Bold },
        { fontSize: 21, fontWeight: FontWeight.Bold },
        { fontSize: 18, fontWeight: FontWeight.Bold },
        { fontSize: 16, fontWeight: FontWeight.Bold },
        { fontSize: 16, fontWeight: FontWeight.Medium },
        { fontSize: 16, fontWeight: FontWeight.Medium }
      ],
      code: {
        fontSize: 14, backgroundColor: '#F5F5F5', borderRadius: 10,
        copyIconColor: '#666666',
        fontColor: { text: '#222222', string: '#276749', keyword: '#2458A6',
          type: '#2458A6', symbol: '#555555', number: '#935616', boolean: '#2458A6' }
      },
      codeSpan: { backgroundColor: '#F2F3F4', borderRadius: 4 }
    }
  };

  aboutToAppear(): void { this.parse(); }

  @Monitor('text')
  private parse(): void {
    try {
      // Parse the latest snapshot synchronously: asynchronous parses can finish
      // out of order while SSE chunks arrive and overwrite newer text.
      this.tokens = lexer(this.text, { gfm: true });
      this.parseFailed = false;
    } catch (_) {
      this.parseFailed = true;
    }
  }

  build() {
    if (this.failed || this.parseFailed) {
      Text(this.text).fontSize(16).lineHeight(25)
        .fontColor(this.failed ? '#A64B3D' : '#222222').copyOption(CopyOptions.InApp)
    } else {
      Column({ space: 10 }) {
        ForEach(this.tokens, (token: Token) => {
          if (token.type === 'code') {
            // The library snapshots code only at creation. Bind directly to
            // the latest token so an unfinished fence updates while streaming.
            Scroll() {
              Text((token as Tokens.Code).text).fontFamily('monospace')
                .fontSize(14).fontColor('#222222').lineHeight(22)
                .copyOption(CopyOptions.InApp).padding(12)
            }.width('100%').scrollable(ScrollDirection.Horizontal)
            .backgroundColor('#F5F5F5').borderRadius(10)
          } else if (token.type === 'table') {
            MarkdownTable({ table: token as Tokens.Table })
          } else if (token.type !== 'space') {
            Markdown({
              token: [token], options: this.options, paddings: 0, scrollBar: BarState.Off,
              nestedScroll: {
                scrollForward: NestedScrollMode.PARENT_FIRST,
                scrollBackward: NestedScrollMode.PARENT_FIRST
              }
            }).width('100%')
          }
        }, (token: Token, index: number) => `${index}:${token.raw}`)
      }.width('100%').alignItems(HorizontalAlign.Start)
    }
  }
}
