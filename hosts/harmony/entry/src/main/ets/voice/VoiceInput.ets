import { speechRecognizer } from '@kit.CoreSpeechKit';
import { abilityAccessCtrl, common } from '@kit.AbilityKit';
import { BusinessError } from '@kit.BasicServicesKit';

// Local Mandarin dictation. Audio is captured by the system engine, not uploaded.
export class VoiceInput {
  private engine?: speechRecognizer.SpeechRecognitionEngine;
  private session: string = '';
  private generation: number = 0;
  private timer: number = -1;
  private finishing: boolean = false;
  private onText: (text: string) => void;
  private onState: (state: string) => void;
  private onError: (message: string) => void;
  constructor(onText: (text: string) => void, onState: (state: string) => void,
    onError: (message: string) => void) {
    this.onText = onText;
    this.onState = onState;
    this.onError = onError;
  }

  async start(context: common.UIAbilityContext): Promise<void> {
    if (this.session) { return; }
    const generation = ++this.generation;
    this.session = `voice_${Date.now()}_${generation}`;
    this.onState('准备中…');
    try {
      const permission = await abilityAccessCtrl.createAtManager().requestPermissionsFromUser(context, ['ohos.permission.MICROPHONE']);
      if (generation !== this.generation) { return; }
      if (permission.authResults.length !== 1 || permission.authResults[0] !== 0) {
        throw new Error('请允许麦克风权限后再试');
      }
      const engine = await speechRecognizer.createEngine({ language: 'zh-CN', online: 1,
        extraParams: { locate: 'CN', recognizerMode: 'short' } });
      if (generation !== this.generation) { engine.shutdown(); return; }
      this.engine = engine;
      const active = (id: string): boolean => generation === this.generation && id === this.session;
      engine.setListener({
        onStart: (id: string, _message: string) => { if (active(id)) { this.onState('正在聆听…'); } },
        onEvent: (_id: string, _code: number, _message: string) => {},
        onResult: (id: string, result: speechRecognizer.SpeechRecognitionResult) => {
          if (active(id)) { this.onText(result.result); }
        },
        onComplete: (id: string, _message: string) => { if (active(id)) { this.release(); } },
        onError: (id: string, code: number, _message: string) => {
          if (active(id)) { this.release(); this.onError(`语音识别失败（${code}），请重试`); }
        }
      });
      engine.startListening({ sessionId: this.session,
        audioInfo: { audioType: 'pcm', sampleRate: 16000, soundChannel: 1, sampleBit: 16 },
        extraParams: { recognitionMode: 0 } });
      this.timer = setTimeout(() => { this.finish(); }, 55000);
    } catch (error) {
      if (generation !== this.generation) { return; }
      const failure = error as BusinessError;
      this.release();
      this.onError(failure.code ? `无法启动本地语音识别（${failure.code}）` : failure.message);
    }
  }

  finish(): void {
    if (!this.session || this.finishing) { return; }
    if (!this.engine) { this.cancel(); return; }
    this.finishing = true;
    this.onState('正在识别…');
    try {
      this.engine.finish(this.session);
      if (this.timer !== -1) { clearTimeout(this.timer); }
      if (this.session) {
        this.timer = setTimeout(() => { this.cancel(); this.onError('语音识别超时，请重试'); }, 10000);
      }
    } catch (_) { this.cancel(); this.onError('结束录音失败，请重试'); }
  }

  cancel(): void {
    const engine = this.engine;
    const session = this.session;
    // Invalidate callbacks before cancelling, including pending permission/engine creation.
    ++this.generation;
    if (engine && session) { try { engine.cancel(session); } catch (_) {} }
    this.release();
  }
  private release(): void {
    ++this.generation;
    const engine = this.engine;
    this.engine = undefined;
    this.session = '';
    this.finishing = false;
    if (this.timer !== -1) { clearTimeout(this.timer); this.timer = -1; }
    if (engine) { try { engine.shutdown(); } catch (_) {} }
    this.onState('');
  }
}
