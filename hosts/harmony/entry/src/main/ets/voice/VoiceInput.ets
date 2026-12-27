import { audio } from '@kit.AudioKit';
import { abilityAccessCtrl, common } from '@kit.AbilityKit';
import { fileIo as fs } from '@kit.CoreFileKit';
import { webSocket } from '@kit.NetworkKit';
import { BusinessError } from '@kit.BasicServicesKit';
import { SystemVoiceInput } from './SystemVoiceInput';

interface ServiceConfig { mode?: string; serviceUrl?: string; serviceToken?: string; serviceCaPem?: string; }
interface AsrEvent { type: string; text?: string; error?: string; }

// One tap starts PCM streaming; server-side VAD ends the utterance automatically.
export class VoiceInput {
  private local: SystemVoiceInput;
  private localMode: boolean = false;
  private capturer?: audio.AudioCapturer;
  private socket?: webSocket.WebSocket;
  private sendTail: Promise<void> = Promise.resolve();
  private queuedBytes: number = 0;
  private generation: number = 0;
  private active: boolean = false;
  private finishing: boolean = false;
  private endpoint: boolean = false;
  private timer: number = -1;
  private onText: (text: string) => void;
  private onState: (state: string) => void;
  private onError: (message: string) => void;

  constructor(onText: (text: string) => void, onState: (state: string) => void,
    onError: (message: string) => void) {
    this.onText = onText; this.onState = onState; this.onError = onError;
    this.local = new SystemVoiceInput(onText, onState, onError);
  }

  async start(context: common.UIAbilityContext): Promise<void> {
    if (this.active) { return; }
    const generation = ++this.generation;
    this.active = true; this.finishing = false; this.endpoint = false;
    this.queuedBytes = 0; this.sendTail = Promise.resolve();
    this.onState('连接语音服务…');
    try {
      const config = JSON.parse(fs.readTextSync(`${context.filesDir}/model.local.json`)) as ServiceConfig;
      this.localMode = config.mode === 'local';
      if (this.localMode) { this.active = false; await this.local.start(context); return; }
      if (!config.serviceUrl?.startsWith('https://') || !config.serviceToken || !config.serviceCaPem) {
        throw new Error('请先配置云端语音服务');
      }
      const permission = await abilityAccessCtrl.createAtManager().requestPermissionsFromUser(context, ['ohos.permission.MICROPHONE']);
      if (generation !== this.generation) { return; }
      if (permission.authResults[0] !== 0) { throw new Error('请允许麦克风权限后再试'); }
      const caPath = `${context.filesDir}/speech-service-ca.pem`;
      const cert = fs.openSync(caPath, fs.OpenMode.CREATE | fs.OpenMode.WRITE_ONLY | fs.OpenMode.TRUNC);
      try { fs.writeSync(cert.fd, config.serviceCaPem); } finally { fs.closeSync(cert); }
      const socket = webSocket.createWebSocket(); this.socket = socket;
      socket.on('message', (error: BusinessError, data: string | ArrayBuffer) => {
        if (generation !== this.generation) { return; }
        if (error || typeof data !== 'string') { this.fail(generation, '语音服务返回异常'); return; }
        try { this.receive(JSON.parse(data) as AsrEvent, generation); }
        catch (_) { this.fail(generation, '语音服务返回异常'); }
      });
      socket.on('error', (_error: BusinessError) => { this.fail(generation, '语音连接失败，请检查网络后重试'); });
      socket.on('close', () => { this.fail(generation, '语音连接已断开，请重试'); });
      this.setTimer(generation, 10000, '语音连接超时，请重试');
      const connected = await socket.connect(`${config.serviceUrl.replace('https://', 'wss://')}/asr/stream`, {
        header: { 'Authorization': `Bearer ${config.serviceToken}` }, caPath: caPath
      });
      if (generation === this.generation && !connected) { this.fail(generation, '语音连接失败，请重试'); }
    } catch (error) {
      const failure = error as BusinessError;
      this.fail(generation, failure.message || '无法启动语音输入，请重试');
    }
  }

  private receive(event: AsrEvent, generation: number): void {
    if (event.type === 'ready') { this.capture(generation); }
    else if (event.type === 'endpoint') {
      this.endpoint = true; this.finishing = true;
      this.onState('SenseVoice 正在识别…'); this.releaseMicrophone();
      this.setTimer(generation, 20000, '语音识别超时，请重试');
    } else if (event.type === 'final') {
      if (!event.text?.trim()) { this.fail(generation, '没有识别到语音，请重试'); return; }
      this.onText(event.text); this.cancel();
    } else if (event.type === 'error') {
      this.fail(generation, event.error?.startsWith('No speech') ? '没有检测到说话声，请重试' : (event.error || '语音识别失败'));
    } else { this.fail(generation, '未知语音服务消息'); }
  }

  private async capture(generation: number): Promise<void> {
    try {
      const capturer = await audio.createAudioCapturer({
        streamInfo: { samplingRate: audio.AudioSamplingRate.SAMPLE_RATE_16000,
          channels: audio.AudioChannel.CHANNEL_1, sampleFormat: audio.AudioSampleFormat.SAMPLE_FORMAT_S16LE,
          encodingType: audio.AudioEncodingType.ENCODING_TYPE_RAW },
        capturerInfo: { source: audio.SourceType.SOURCE_TYPE_MIC, capturerFlags: 0 }
      });
      if (generation !== this.generation || this.finishing) { await capturer.release(); return; }
      this.capturer = capturer;
      capturer.on('readData', (buffer: ArrayBuffer) => {
        if (generation !== this.generation || this.finishing) { return; }
        // Bound unsent audio to three seconds; never grow an unlimited queue.
        if (this.queuedBytes + buffer.byteLength > 96000) {
          setTimeout(() => { this.fail(generation, '网络较慢，语音上传已停止，请重试'); }, 0); return;
        }
        for (let offset = 0; offset < buffer.byteLength; offset += 16384) {
          this.enqueue(buffer.slice(offset, Math.min(offset + 16384, buffer.byteLength)), generation);
        }
      });
      await capturer.start();
      if (generation !== this.generation) { return; }
      this.onState('正在聆听，说完停顿即可…');
      if (this.timer !== -1) { clearTimeout(this.timer); }
      this.timer = setTimeout(() => { if (generation === this.generation) { this.finish(); } }, 60000);
    } catch (_) { this.fail(generation, '无法启动麦克风，请重试'); }
  }

  private enqueue(buffer: ArrayBuffer, generation: number): void {
    this.queuedBytes += buffer.byteLength;
    this.sendTail = this.sendTail.then(async () => {
      if (generation === this.generation && !this.endpoint) {
        const sent = await this.socket?.send(buffer);
        if (!sent) { throw new Error('Audio send failed'); }
      }
      if (generation === this.generation) { this.queuedBytes -= buffer.byteLength; }
    }).catch(() => { this.fail(generation, '语音上传失败，请重试'); });
  }

  finish(): void {
    if (this.localMode) { this.local.finish(); return; }
    if (!this.active || this.finishing) { return; }
    if (!this.capturer) { this.cancel(); return; }
    this.finishing = true;
    this.onState('SenseVoice 正在识别…');
    this.finishStream(this.generation);
  }

  private async finishStream(generation: number): Promise<void> {
    this.setTimer(generation, 20000, '语音识别超时，请重试');
    await this.releaseMicrophone();
    await this.sendTail;
    if (generation !== this.generation || this.endpoint) { return; }
    try { await this.socket?.send('{"type":"finish"}'); }
    catch (_) { this.fail(generation, '语音上传失败，请重试'); }
  }

  private setTimer(generation: number, ms: number, message: string): void {
    if (this.timer !== -1) { clearTimeout(this.timer); }
    this.timer = setTimeout(() => { this.fail(generation, message); }, ms);
  }

  private fail(generation: number, message: string): void {
    if (generation !== this.generation) { return; }
    this.cancel(); this.onError(message);
  }

  private async releaseMicrophone(): Promise<void> {
    const capturer = this.capturer; this.capturer = undefined;
    if (capturer) {
      try { await capturer.stop(); } catch (_) {}
      try { await capturer.release(); } catch (_) {}
    }
  }

  cancel(): void {
    ++this.generation; this.local.cancel();
    if (this.timer !== -1) { clearTimeout(this.timer); this.timer = -1; }
    const socket = this.socket; this.socket = undefined;
    if (socket) { socket.close().catch(() => {}); }
    this.releaseMicrophone();
    this.queuedBytes = 0; this.active = false; this.finishing = false; this.endpoint = false;
    this.onState('');
  }
}
