/**
 * App class -- Widget-side MCP Apps protocol client
 *
 * Aligns with the `@modelcontextprotocol/ext-apps` App class API surface.
 * Widgets use this to communicate with the host via postMessage JSON-RPC.
 */

import { PostMessageTransport } from './transport';
import type { CallToolParams, CallToolResult, HostContext, AppOptions, AppCapabilities } from './types';

// =============================================================================
// Lifecycle callback types
// =============================================================================

type ToolInputCallback = (params: Record<string, unknown>) => void;
type ToolResultCallback = (result: CallToolResult) => void;
type ToolCancelledCallback = () => void;
type HostContextChangedCallback = (ctx: HostContext) => void;
type TeardownCallback = () => void;

// =============================================================================
// App Class
// =============================================================================

/**
 * MCP Apps protocol-aligned widget-side client.
 *
 * Manages the postMessage transport to the host and provides methods for
 * calling server tools, sending messages, opening links, and logging.
 *
 * @example
 * ```typescript
 * import { App } from '@pmcp/widget-runtime';
 *
 * const app = new App({ name: 'chess-widget', version: '1.0.0' });
 * await app.connect();
 *
 * const result = await app.callServerTool({
 *   name: 'chess_move',
 *   arguments: { from: 'e2', to: 'e4' },
 * });
 * ```
 */
export class App {
  private _name: string;
  private _version: string;
  private _capabilities: AppCapabilities;
  private _transport: PostMessageTransport | null = null;
  private _hostContext: HostContext | undefined = undefined;
  private _connected = false;

  /**
   * MCP Apps protocol version aligned with @modelcontextprotocol/ext-apps@1.2.2.
   */
  static readonly PROTOCOL_VERSION = '2026-01-26';

  // Lifecycle callbacks (setter-based, matching MCP Apps spec)
  ontoolinput: ToolInputCallback | null = null;
  ontoolresult: ToolResultCallback | null = null;
  ontoolcancelled: ToolCancelledCallback | null = null;
  onhostcontextchanged: HostContextChangedCallback | null = null;
  onteardown: TeardownCallback | null = null;

  constructor(options: AppOptions) {
    this._name = options.name;
    this._version = options.version;
    this._capabilities = options.capabilities ?? {};
  }

  /**
   * Connect to the host by creating a PostMessageTransport to window.parent
   * and performing the MCP Apps handshake, in the spec's order: send the
   * `ui/initialize` request, receive the host's response, then send
   * `ui/notifications/initialized`. Hosts deliver tool input and tool result
   * only after that notification.
   *
   * Gracefully degrades: if connect() times out (2 seconds) or the request
   * fails, logs a warning and resolves anyway to allow standalone usage
   * without a host. No `ui/notifications/initialized` is sent then: there is
   * no host to tell.
   */
  async connect(): Promise<void> {
    if (this._connected) {
      return;
    }

    if (typeof window === 'undefined') {
      console.warn('[App] No window object -- running outside browser. Skipping connect.');
      return;
    }

    const targetOrigin = this._resolveTargetOrigin();

    this._transport = new PostMessageTransport({
      targetWindow: window.parent,
      targetOrigin,
      timeout: 30000,
    });

    // Listen for incoming notifications from host
    this._transport.onNotification((method, params) => {
      this._handleNotification(method, params);
    });

    // Attempt initialization handshake with a 2s timeout.
    // Params aligned with @modelcontextprotocol/ext-apps@1.2.2 protocol.
    try {
      const result = await Promise.race([
        this._transport.send('ui/initialize', {
          appInfo: { name: this._name, version: this._version },
          appCapabilities: this._capabilities,
          protocolVersion: App.PROTOCOL_VERSION,
        }),
        new Promise<null>((resolve) => setTimeout(() => resolve(null), 2000)),
      ]);

      if (result && typeof result === 'object') {
        // The MCP Apps protocol wraps hostContext inside an envelope:
        // { protocolVersion, hostInfo, hostCapabilities, hostContext }
        // Unwrap if present; fall back to treating the whole result as context.
        const r = result as Record<string, unknown>;
        this._hostContext = (r.hostContext ?? result) as HostContext;
        // The handshake's last step: tell the host this App processed the
        // response and is ready for tool input and tool result.
        this._transport.notify('ui/notifications/initialized');
      } else {
        console.warn(
          '[App] Host did not respond to ui/initialize within 2s. ' +
          'Running in standalone mode (no host bridge).'
        );
      }
    } catch (err) {
      console.warn('[App] ui/initialize failed:', err);
    }

    this._connected = true;
  }

  /**
   * Call a server-side MCP tool through the host bridge.
   *
   * @param params - Tool name and optional arguments
   * @returns The tool call result
   */
  async callServerTool(params: CallToolParams): Promise<CallToolResult> {
    if (!this._transport) {
      console.warn('[App] Not connected. Call connect() first.');
      return App._errorResult('App is not connected to a host. Call connect() first.');
    }

    try {
      const result = await this._transport.send('tools/call', {
        name: params.name,
        arguments: params.arguments,
      });
      return (result as CallToolResult) ?? { content: [] };
    } catch (err) {
      console.error('[App] callServerTool failed:', err);
      return App._errorResult(String((err as Error)?.message ?? err));
    }
  }

  /**
   * Send a follow-up message to the AI conversation.
   *
   * @param params - Message parameters
   */
  async sendMessage(params: { message: string }): Promise<void> {
    if (!this._transport) {
      console.warn('[App] Not connected. Call connect() first.');
      return;
    }

    try {
      await this._transport.send('ui/message', params);
    } catch (err) {
      console.warn('[App] sendMessage not supported by host:', err);
    }
  }

  /**
   * Update the model context the host holds for this widget
   * (`ui/update-model-context`).
   *
   * Unlike `sendMessage`, a host rejection is rethrown so the widget can tell
   * that the update did not land.
   *
   * @param params - The context to give the model
   */
  async updateModelContext(params: Record<string, unknown>): Promise<void> {
    if (!this._transport) {
      console.warn('[App] Not connected. Call connect() first.');
      return;
    }

    await this._transport.send('ui/update-model-context', params);
  }

  /**
   * Open an external URL via the host.
   *
   * @param params - URL parameters
   */
  async openLink(params: { url: string }): Promise<void> {
    if (!this._transport) {
      console.warn('[App] Not connected. Call connect() first.');
      return;
    }

    try {
      await this._transport.send('ui/openLink', params);
    } catch (err) {
      console.warn('[App] openLink not supported by host:', err);
    }
  }

  /**
   * Send a log entry to the host for debugging.
   *
   * @param params - Log parameters
   */
  sendLog(params: { level: string; message: string; data?: unknown }): void {
    if (!this._transport) {
      return;
    }

    // Notifications are fire-and-forget
    this._transport.notify('ui/log', params as Record<string, unknown>);
  }

  /**
   * Get the host context received during initialization.
   *
   * @returns The host context or undefined if not yet initialized
   */
  getHostContext(): HostContext | undefined {
    return this._hostContext;
  }

  /**
   * Whether the App is connected to a host.
   */
  get connected(): boolean {
    return this._connected;
  }

  /**
   * The app name.
   */
  get name(): string {
    return this._name;
  }

  /**
   * The app version.
   */
  get version(): string {
    return this._version;
  }

  /**
   * Disconnect from the host and clean up resources.
   */
  destroy(): void {
    if (this.onteardown) {
      this.onteardown();
    }
    if (this._transport) {
      this._transport.destroy();
      this._transport = null;
    }
    this._connected = false;
    this._hostContext = undefined;
  }

  // ===========================================================================
  // Private
  // ===========================================================================

  /**
   * Normalize long-form MCP spec notification method names to the short
   * form used internally by the App class switch statement.
   *
   * Long form: `ui/notifications/tool-result`
   * Short form: `ui/toolResult`
   *
   * IMPORTANT: Keep in sync with src/server/mcp_apps/adapter.rs (ALIASES in McpApps bridge)
   */
  private static readonly _METHOD_ALIASES: Record<string, string> = {
    'ui/notifications/tool-result': 'ui/toolResult',
    'ui/notifications/tool-input': 'ui/toolInput',
    'ui/notifications/tool-input-partial': 'ui/toolInputPartial',
    'ui/notifications/tool-cancelled': 'ui/toolCancelled',
    'ui/notifications/host-context-changed': 'ui/hostContextChanged',
  };

  /** A tool result that carries `message` as its only text content. */
  private static _errorResult(message: string): CallToolResult {
    return { content: [{ type: 'text', text: message }], isError: true };
  }

  private _normalizeMethod(method: string): string {
    return App._METHOD_ALIASES[method] ?? method;
  }

  private _resolveTargetOrigin(): string {
    // srcdoc iframes have origin "null" and cannot target a specific origin.
    // Detect this case and use "*" to allow communication with the host.
    if (window.origin === 'null' || window.location.origin === 'null') {
      return '*';
    }

    // In a regular iframe, use document.referrer to find the parent's origin.
    try {
      if (document.referrer) {
        const url = new URL(document.referrer);
        return url.origin;
      }
    } catch {
      // Ignore URL parsing errors
    }

    // Fallback: same origin
    return window.location.origin;
  }

  private _handleNotification(method: string, params?: Record<string, unknown>): void {
    const normalized = this._normalizeMethod(method);
    switch (normalized) {
      case 'ui/toolInput':
        if (this.ontoolinput && params) {
          this.ontoolinput(params);
        }
        break;
      case 'ui/toolResult':
        if (this.ontoolresult && params) {
          this.ontoolresult(params as unknown as CallToolResult);
        }
        break;
      case 'ui/toolCancelled':
        if (this.ontoolcancelled) {
          this.ontoolcancelled();
        }
        break;
      case 'ui/hostContextChanged':
        if (params) {
          this._hostContext = params as unknown as HostContext;
          if (this.onhostcontextchanged) {
            this.onhostcontextchanged(this._hostContext);
          }
        }
        break;
      case 'ui/teardown':
        this.destroy();
        break;
    }
  }
}
