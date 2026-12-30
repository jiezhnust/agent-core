import { socket, webSocket } from '@kit.NetworkKit';
import { common } from '@kit.AbilityKit';
import { fileIo } from '@kit.CoreFileKit';
import { hilog } from '@kit.PerformanceAnalysisKit';
import { backgroundTaskManager } from '@kit.BackgroundTasksKit';
import { wantAgent } from '@kit.AbilityKit';


interface Provision { serviceUrl: string; serviceToken: string; serviceCaPem: string; phoneTunnelPort?: number; }
interface Control { type: string; id?: number; text?: string; }

export class PhoneTunnel {
  static shared: PhoneTunnel = new PhoneTunnel();
  onLog: (line: string) => void = () => {};
  onStatus: (status: string) => void = () => {};
  onResult: (text: string) => void = () => {};
  private ws: webSocket.WebSocket | undefined = undefined;
  private tcp: socket.TCPSocket | undefined = undefined;
  private streamId: number = 0;
  private host: string = '127.0.0.1';
  private port: number = 0;
  private running: boolean = false;
  private pendingBytes: number = 0;
  private pendingInputBytes: number = 0;
  private outQueue: Promise<void> = Promise.resolve();
  private inQueue: Promise<void> = Promise.resolve();
  private backgroundContext: common.UIAbilityContext | undefined = undefined;
  private diagnosticPath: string = '';
  private diagnosticsRegistered: boolean = false;
  private enabled: boolean = false;
  private retryContext?: common.UIAbilityContext;
  private retryTimer: number = -1;
  private connectTimer: number = -1;
  private retryAttempt: number = 0;

  async startConfigured(context: common.UIAbilityContext): Promise<void> {
    if (this.enabled) { return; }
    try {
      const config = JSON.parse(fileIo.readTextSync(`${context.filesDir}/model.local.json`)) as Provision;
      if (!config.phoneTunnelPort) { return; }
      await this.start(context, '127.0.0.1', config.phoneTunnelPort);
    } catch (error) {
      this.log(`Tunnel startup failed: ${JSON.stringify(error)}`);
    }
  }

  private setupDiagnostics(context: common.UIAbilityContext): void {
    this.diagnosticPath = `${context.filesDir}/bridge-diagnostics.log`;
    if (this.diagnosticsRegistered) { return; }
    backgroundTaskManager.on('continuousTaskCancel', (info) => {
      this.backgroundContext = undefined;
      this.log(`后台任务被撤销：${JSON.stringify(info)}`);
    });
    backgroundTaskManager.on('continuousTaskSuspend', (info) => {
      this.log(`后台任务被挂起：${JSON.stringify(info)}`);
    });
    backgroundTaskManager.on('continuousTaskActive', (info) => {
      this.log(`后台任务被激活：${JSON.stringify(info)}`);
    });
    this.diagnosticsRegistered = true;
    this.log('后台任务诊断监听已启动');
  }

  log(message: string): void {
    const line = `${new Date().toLocaleTimeString()} ${message}`;
    hilog.info(0x1001, 'PhoneBridge', '%{public}s', message);
    if (this.diagnosticPath) {
      try {
        const file = fileIo.openSync(this.diagnosticPath,
          fileIo.OpenMode.CREATE | fileIo.OpenMode.READ_WRITE | fileIo.OpenMode.APPEND);
        try { fileIo.writeSync(file.fd, `${new Date().toISOString()} ${message}\n`); }
        finally { fileIo.closeSync(file); }
      } catch (_) { /* Diagnostics must not interrupt the transport. */ }
    }
    this.onLog(line);
  }

  private validate(host: string, port: number): void {
    if (!/^(127\.0\.0\.1|192\.168\.\d{1,3}\.\d{1,3}|10\.\d{1,3}\.\d{1,3}\.\d{1,3})$/.test(host) ||
      !Number.isInteger(port) || port < 1 || port > 65535) {
      throw new Error('请输入本机或局域网地址及有效端口');
    }
  }

  async probe(host: string, port: number): Promise<void> {
    this.validate(host, port);
    const probe = socket.constructTCPSocketInstance();
    try {
      await probe.connect({ address: { address: host, port: port, family: 1 }, timeout: 5000 });
      this.log(`TCP 探测成功 ${host}:${port}（不等于 HDC 已授权）`);
    } finally { await probe.close().catch(() => {}); }
  }

  async start(context: common.UIAbilityContext, host: string, port: number,
    enableBackground: boolean = true): Promise<void> {
    this.validate(host, port);
    if (enableBackground) { this.setupDiagnostics(context as common.UIAbilityContext); }
    this.stop();
    this.host = host; this.port = port;
    this.enabled = true;
    this.retryContext = context;
    await this.connect(context, enableBackground).catch((error: Error) => {
      this.log(`连接失败：${error.message}`);
      this.scheduleReconnect();
    });
  }

  private async connect(context: common.UIAbilityContext, enableBackground: boolean = true): Promise<void> {
    if (!this.enabled || this.ws) { return; }
    const config = JSON.parse(fileIo.readTextSync(`${context.filesDir}/model.local.json`)) as Provision;
    if (!config.serviceUrl.startsWith('https://') || config.serviceToken.length < 24 || !config.serviceCaPem) {
      throw new Error('Missing encrypted tunnel configuration');
    }
    const caPath = `${context.filesDir}/phone-tunnel-ca.pem`;
    const file = fileIo.openSync(caPath, fileIo.OpenMode.CREATE | fileIo.OpenMode.WRITE_ONLY | fileIo.OpenMode.TRUNC);
    try { fileIo.writeSync(file.fd, config.serviceCaPem); } finally { fileIo.closeSync(file); }
    this.running = true;
    this.onStatus('正在连接…');
    const ws = webSocket.createWebSocket();
    this.ws = ws;
    this.connectTimer = setTimeout(() => { this.disconnected(ws, '连接超时'); }, 15000);
    ws.on('open', () => {
      if (this.ws !== ws) { return; }
      this.clearConnectTimer();
      this.onStatus('加密通道已连接'); this.log('WSS 连接成功，已验证服务器证书');
    });
    ws.on('message', (error, data: string | ArrayBuffer) => {
      if (error || this.ws !== ws) { return; }
      if (typeof data === 'string') {
        this.control(data).catch((err: Error) => { this.log(`控制消息失败：${err.message}`); });
      } else { this.receive(data); }
    });
    ws.on('close', (error, result) => {
      if (this.ws !== ws) { return; }
      this.log(`WSS 关闭详情：${JSON.stringify(error)} ${JSON.stringify(result)}`);
      if (result.code === 1008) {
        this.log('云端拒绝认证，停止重试；请检查配置'); this.stop(); return;
      }
      this.disconnected(ws, '云端通道已关闭');
    });
    ws.on('error', (error) => { this.disconnected(ws, `通道错误：${error.code}`); });
    try {
      await ws.connect(`${config.serviceUrl.replace('https://', 'wss://')}/devices/phone/tunnel`, {
        header: { 'Authorization': `Bearer ${config.serviceToken}` }, caPath: caPath,
        skipServerCertVerification: false, pingInterval: 15, pongTimeout: 10
      });
      if (this.ws !== ws || !this.enabled) { return; }
      if (enableBackground && !this.backgroundContext) { try {
        const agent = await wantAgent.getWantAgent({
          wants: [{ bundleName: 'com.zj67.myapplication', abilityName: 'EntryAbility' }],
          operationType: wantAgent.OperationType.START_ABILITY,
          requestCode: 0, wantAgentFlags: [wantAgent.WantAgentFlags.UPDATE_PRESENT_FLAG]
        });
        await backgroundTaskManager.startBackgroundRunning(context as common.UIAbilityContext,
          backgroundTaskManager.BackgroundMode.DATA_TRANSFER, agent);
        if (this.ws !== ws || !this.running) {
          await backgroundTaskManager.stopBackgroundRunning(context as common.UIAbilityContext);
          return;
        }
        this.backgroundContext = context as common.UIAbilityContext;
        this.log('后台数据传输任务已申请；系统仍可能撤销闲置任务');
      } catch (error) {
        this.log(`后台任务申请失败，仅前台可用：${JSON.stringify(error)}`);
      } }
    } catch (error) { this.disconnected(ws, '建立连接失败'); }
  }

  private clearConnectTimer(): void {
    if (this.connectTimer !== -1) { clearTimeout(this.connectTimer); this.connectTimer = -1; }
  }

  private disconnected(ws: webSocket.WebSocket, reason: string): void {
    if (this.ws !== ws) { return; }
    this.ws = undefined; this.running = false;
    this.clearConnectTimer(); this.closeTcp();
    ws.close().catch(() => {});
    this.log(reason);
    // Keep the existing background task across a transient network outage.
    this.scheduleReconnect();
  }

  private scheduleReconnect(): void {
    const context = this.retryContext;
    if (!this.enabled || !context || this.retryTimer !== -1) { return; }
    const delay = Math.min(30000, 1000 * Math.pow(2, Math.min(this.retryAttempt++, 5))) + Math.floor(Math.random() * 250);
    this.onStatus(`连接已断开，${Math.ceil(delay / 1000)} 秒后自动重连`);
    this.log(`自动重连计划：第 ${this.retryAttempt} 次，等待 ${delay}ms`);
    this.retryTimer = setTimeout(() => {
      this.retryTimer = -1;
      if (!this.enabled) { return; }
      this.connect(context).catch((error: Error) => {
        this.log(`重连失败：${error.message}`); this.scheduleReconnect();
      });
    }, delay);
  }

  private async control(raw: string): Promise<void> {
    const message = JSON.parse(raw) as Control;
    if (message.type === 'open' && message.id !== undefined) {
      this.closeTcp();
      const id = message.id;
      this.streamId = id;
      const tcp = socket.constructTCPSocketInstance();
      this.tcp = tcp;
      tcp.on('message', (data: socket.SocketMessageInfo) => {
        if (this.tcp !== tcp || this.streamId !== id) { return; }
        const packet = new Uint8Array(data.message.byteLength + 4);
        new DataView(packet.buffer).setUint32(0, id);
        packet.set(new Uint8Array(data.message), 4);
        this.sendBytes(packet.buffer as ArrayBuffer);
      });
      tcp.on('close', () => {
        if (this.tcp !== tcp) { return; }
        this.tcp = undefined;
        this.sendControl({ type: 'close', id: id }); this.log('本机 HDC 数据流已关闭');
      });
      tcp.on('error', (error) => { this.log(`本机 TCP 错误：${error.code}`); });
      try {
        await tcp.connect({ address: { address: this.host, port: this.port, family: 1 }, timeout: 5000 });
        if (!this.running || this.tcp !== tcp) { await tcp.close(); return; }
        this.sendControl({ type: 'ready', id: id }); this.log('云端已连接本机 HDC 数据流');
      } catch (error) {
        this.sendControl({ type: 'failed', id: id }); this.closeTcp();
        this.log(`本机 HDC 连接失败 ${this.host}:${this.port}：请核对系统无线调试端口。${JSON.stringify(error)}`);
      }
    } else if (message.type === 'close' && message.id === this.streamId) {
      this.closeTcp();
    } else if (message.type === 'result' || message.type === 'status') {
      if (message.type === 'status') { this.retryAttempt = 0; }
      this.log(message.text ?? message.type);
      if (message.type === 'result') { this.onResult(message.text ?? '无返回内容'); }
    }
  }

  private receive(packet: ArrayBuffer): void {
    if (packet.byteLength < 4) { return; }
    const id = new DataView(packet).getUint32(0);
    const tcp = this.tcp;
    if (!tcp || id !== this.streamId) { return; }
    const data = packet.slice(4);
    if (this.pendingInputBytes + data.byteLength > 8 * 1024 * 1024) {
      this.log('接收队列超过上限，已断开'); if (this.ws) { this.disconnected(this.ws, '接收队列溢出'); } return;
    }
    this.pendingInputBytes += data.byteLength;
    this.inQueue = this.inQueue.then(async () => {
      try {
        if (this.tcp === tcp && this.streamId === id) { await tcp.send({ data: data }); }
      } finally { this.pendingInputBytes -= data.byteLength; }
    }).catch((error: Error) => { this.log(`转发失败：${error.message}`); if (this.tcp === tcp) { this.closeTcp(); } });
  }

  private sendBytes(data: ArrayBuffer): void {
    const ws = this.ws;
    if (!ws || !this.running) { return; }
    if (this.pendingBytes + data.byteLength > 8 * 1024 * 1024) {
      this.disconnected(ws, '发送队列溢出'); return;
    }
    this.pendingBytes += data.byteLength;
    this.outQueue = this.outQueue.then(async () => {
      try { if (this.ws === ws && this.running) { await ws.send(data); } }
      finally { this.pendingBytes -= data.byteLength; }
    }).catch((error: Error) => { this.disconnected(ws, `发送失败：${error.message}`); });
  }

  private sendControl(message: Control): void {
    const ws = this.ws;
    if (ws && this.running) {
      ws.send(JSON.stringify(message)).catch(() => { this.disconnected(ws, '控制消息发送失败'); });
    }
  }

  submitTask(task: string): void {
    if (!this.ws || !this.running) { this.log('请先连接云端'); return; }
    const text = task.trim();
    if (text.length === 0 || text.length > 1000) { this.log('请输入 1–1000 字的任务'); return; }
    this.sendControl({ type: 'task', text: text }); this.log(`已发送任务：${text}`);
  }

  private closeTcp(): void {
    const tcp = this.tcp; this.tcp = undefined;
    if (tcp) { tcp.close().catch(() => {}); }
  }

  stop(): void {
    this.enabled = false; this.retryContext = undefined; this.retryAttempt = 0;
    if (this.retryTimer !== -1) { clearTimeout(this.retryTimer); this.retryTimer = -1; }
    this.clearConnectTimer();
    this.running = false; this.closeTcp();
    this.releaseBackground();
    const ws = this.ws; this.ws = undefined;
    if (ws) { ws.close().catch(() => {}); }
    this.onStatus('未连接');
  }

  private releaseBackground(): void {
    const context = this.backgroundContext;
    this.backgroundContext = undefined;
    if (context) {
      backgroundTaskManager.stopBackgroundRunning(context).catch(() => {});
    }
  }

  // Renew only for a user-initiated task, while the application is foreground.
  async prepareTask(context: common.UIAbilityContext): Promise<void> {
    if (!this.enabled) { return; }
    const previous = this.backgroundContext;
    this.backgroundContext = undefined;
    if (previous) { await backgroundTaskManager.stopBackgroundRunning(previous).catch(() => {}); }
    const agent = await wantAgent.getWantAgent({
      wants: [{ bundleName: 'com.zj67.myapplication', abilityName: 'EntryAbility' }],
      operationType: wantAgent.OperationType.START_ABILITY,
      requestCode: 0, wantAgentFlags: [wantAgent.WantAgentFlags.UPDATE_PRESENT_FLAG]
    });
    await backgroundTaskManager.startBackgroundRunning(context,
      backgroundTaskManager.BackgroundMode.DATA_TRANSFER, agent);
    this.backgroundContext = context;
    this.log('用户发起任务，后台数据传输授权已重新申请');
  }
}
