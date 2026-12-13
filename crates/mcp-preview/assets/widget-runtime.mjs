// src/utils.ts
function firstTextOf(content) {
  if (!Array.isArray(content)) {
    return void 0;
  }
  for (const item of content) {
    if (item && typeof item === "object") {
      const block = item;
      if (block.type === "text" && typeof block.text === "string") {
        return block.text;
      }
    }
  }
  return void 0;
}
function detectHost() {
  if (typeof window === "undefined") {
    return "unknown";
  }
  if (window.openai) {
    return "chatgpt";
  }
  if (window.mcpBridge) {
    if (window.mcpBridge.sendIntent) {
      return "mcp-ui";
    }
    return "mcp-apps";
  }
  return "unknown";
}
function isWidget() {
  return detectHost() !== "unknown";
}
function isChatGPT() {
  return detectHost() === "chatgpt";
}
function isMcpApps() {
  return detectHost() === "mcp-apps";
}
function isMcpUI() {
  return detectHost() === "mcp-ui";
}
function getBridge() {
  if (typeof window === "undefined") {
    return void 0;
  }
  return window.mcpBridge;
}
async function waitForBridge(timeout = 5e3) {
  if (typeof window === "undefined") {
    return null;
  }
  if (window.mcpBridge) {
    return window.mcpBridge;
  }
  return new Promise((resolve) => {
    const startTime = Date.now();
    const check = () => {
      if (window.mcpBridge) {
        resolve(window.mcpBridge);
        return;
      }
      if (Date.now() - startTime > timeout) {
        resolve(null);
        return;
      }
      requestAnimationFrame(check);
    };
    requestAnimationFrame(check);
  });
}
function createMessageId() {
  return `msg_${Date.now()}_${Math.random().toString(36).substring(2, 9)}`;
}
function serializeState(state, maxSize = 100 * 1024) {
  try {
    const json = JSON.stringify(state);
    if (json.length > maxSize) {
      console.warn(`State too large: ${json.length} bytes (max: ${maxSize})`);
      return null;
    }
    return json;
  } catch (error) {
    console.error("Failed to serialize state:", error);
    return null;
  }
}
function mergeState(target, source) {
  const result = { ...target };
  for (const key of Object.keys(source)) {
    const sourceValue = source[key];
    const targetValue = target[key];
    if (sourceValue !== null && typeof sourceValue === "object" && !Array.isArray(sourceValue) && targetValue !== null && typeof targetValue === "object" && !Array.isArray(targetValue)) {
      result[key] = mergeState(
        targetValue,
        sourceValue
      );
    } else {
      result[key] = sourceValue;
    }
  }
  return result;
}
function debounce(fn, delay) {
  let timeoutId = null;
  return (...args) => {
    if (timeoutId) {
      clearTimeout(timeoutId);
    }
    timeoutId = setTimeout(() => {
      fn(...args);
      timeoutId = null;
    }, delay);
  };
}
function throttle(fn, limit) {
  let inThrottle = false;
  return (...args) => {
    if (!inThrottle) {
      fn(...args);
      inThrottle = true;
      setTimeout(() => {
        inThrottle = false;
      }, limit);
    }
  };
}
function log(level, message, data) {
  const host = detectHost();
  const prefix = `[Widget:${host}]`;
  const logFn = console[level] || console.log;
  if (data !== void 0) {
    logFn(prefix, message, data);
  } else {
    logFn(prefix, message);
  }
}

// src/runtime.ts
function errorTextOf(r) {
  return firstTextOf(r.content) ?? "Unknown error";
}
var WidgetRuntime = class {
  constructor() {
    this._ready = false;
    this._eventHandlers = /* @__PURE__ */ new Map();
    this._state = {};
    this._hostInfo = null;
    this._readyPromise = new Promise((resolve) => {
      this._resolveReady = resolve;
    });
    if (typeof window !== "undefined") {
      if (document.readyState === "loading") {
        document.addEventListener("DOMContentLoaded", () => this._initialize());
      } else {
        this._initialize();
      }
    }
  }
  // ===========================================================================
  // Initialization
  // ===========================================================================
  _initialize() {
    this._hostInfo = this._detectHost();
    this._setupEventListeners();
    if (this._getBridge()) {
      this._markReady();
    } else {
      setTimeout(() => {
        if (this._getBridge()) {
          this._markReady();
        }
      }, 100);
    }
  }
  _detectHost() {
    const capabilities = this._detectCapabilities();
    let type = "unknown";
    let name = "Unknown";
    if (typeof window !== "undefined") {
      if (window.openai) {
        type = "chatgpt";
        name = "ChatGPT";
      } else if (window.mcpBridge) {
        if (window.mcpBridge.sendIntent) {
          type = "mcp-ui";
          name = "MCP-UI Host";
        } else {
          type = "mcp-apps";
          name = "MCP Apps Host";
        }
      }
    }
    return {
      type,
      name,
      ready: this._ready,
      capabilities
    };
  }
  _detectCapabilities() {
    const bridge = this._getBridge();
    const chatgpt = this._getChatGptExtensions();
    return {
      callTool: !!bridge?.callTool,
      readResource: !!bridge?.readResource,
      getPrompt: !!bridge?.getPrompt,
      state: !!chatgpt?.getState && !!chatgpt?.setState,
      sendMessage: !!chatgpt?.sendMessage,
      openExternal: !!bridge?.openExternal,
      notify: !!bridge?.notify,
      sendIntent: !!bridge?.sendIntent,
      uploadFile: !!chatgpt?.uploadFile,
      downloadFile: !!chatgpt?.getFileDownloadUrl,
      displayModes: !!chatgpt?.requestDisplayMode,
      intrinsicHeight: !!chatgpt?.notifyIntrinsicHeight
    };
  }
  _getBridge() {
    if (typeof window === "undefined") return void 0;
    return window.mcpBridge;
  }
  _getChatGptExtensions() {
    return this._getBridge()?.extensions?.chatgpt;
  }
  _markReady() {
    if (this._ready) return;
    this._ready = true;
    if (this._hostInfo) {
      this._hostInfo.ready = true;
      this._hostInfo.capabilities = this._detectCapabilities();
    }
    this._emit("ready", void 0);
    this._resolveReady();
  }
  _setupEventListeners() {
    if (typeof window === "undefined") return;
    window.addEventListener("widgetStateUpdate", ((event) => {
      this._state = event.detail;
      this._emit("stateUpdate", event.detail);
    }));
    window.addEventListener("mcpNotification", ((event) => {
      this._emit("notification", event.detail);
    }));
  }
  // ===========================================================================
  // Public API - Lifecycle
  // ===========================================================================
  /**
   * Wait for the widget runtime to be ready.
   *
   * @returns Promise that resolves when the bridge is available
   *
   * @example
   * ```typescript
   * await runtime.ready();
   * console.log('Bridge is ready!');
   * ```
   */
  ready() {
    return this._readyPromise;
  }
  /**
   * Check if the runtime is ready.
   */
  get isReady() {
    return this._ready;
  }
  /**
   * Get information about the host platform.
   */
  get host() {
    return this._hostInfo ?? {
      type: "unknown",
      name: "Unknown",
      ready: false,
      capabilities: {
        callTool: false,
        readResource: false,
        getPrompt: false,
        state: false,
        sendMessage: false,
        openExternal: false,
        notify: false,
        sendIntent: false,
        uploadFile: false,
        downloadFile: false,
        displayModes: false,
        intrinsicHeight: false
      }
    };
  }
  // ===========================================================================
  // Public API - Tools
  // ===========================================================================
  /**
   * Call an MCP tool.
   *
   * @param name - Tool name
   * @param args - Tool arguments
   * @param options - Call options
   * @returns Tool result
   *
   * @example
   * ```typescript
   * const result = await runtime.callTool('get_weather', { city: 'Seattle' });
   * if (result.success) {
   *   console.log('Weather:', result.data);
   * }
   * ```
   */
  async callTool(name, args, options) {
    const bridge = this._getBridge();
    if (!bridge?.callTool) {
      return { success: false, error: "Tool calls not supported on this host" };
    }
    const timeout = options?.timeout ?? 3e4;
    const controller = new AbortController();
    const signal = options?.signal ?? controller.signal;
    const timeoutId = setTimeout(() => controller.abort(), timeout);
    try {
      const result = await Promise.race([
        bridge.callTool(name, args),
        new Promise((_, reject) => {
          signal.addEventListener("abort", () => reject(new Error("Request aborted")));
        })
      ]);
      clearTimeout(timeoutId);
      if (typeof result === "object" && result !== null) {
        const r = result;
        if (r.error || r.isError) {
          return { success: false, error: errorTextOf(r), isError: true };
        }
        return { success: true, data: result };
      }
      return { success: true, data: result };
    } catch (error) {
      clearTimeout(timeoutId);
      return { success: false, error: error instanceof Error ? error.message : String(error) };
    }
  }
  // ===========================================================================
  // Public API - Resources
  // ===========================================================================
  /**
   * Read an MCP resource.
   *
   * @param uri - Resource URI
   * @returns Resource contents
   *
   * @example
   * ```typescript
   * const result = await runtime.readResource('file:///config.json');
   * if (result) {
   *   console.log('Config:', result.contents);
   * }
   * ```
   */
  async readResource(uri) {
    const bridge = this._getBridge();
    if (!bridge?.readResource) {
      console.warn("Resource reading not supported on this host");
      return null;
    }
    try {
      const result = await bridge.readResource(uri);
      return result;
    } catch (error) {
      console.error("Failed to read resource:", error);
      return null;
    }
  }
  // ===========================================================================
  // Public API - Prompts
  // ===========================================================================
  /**
   * Get an MCP prompt.
   *
   * @param name - Prompt name
   * @param args - Prompt arguments
   * @returns Prompt result
   *
   * @example
   * ```typescript
   * const prompt = await runtime.getPrompt('analyze_code', { language: 'rust' });
   * if (prompt) {
   *   console.log('Prompt messages:', prompt.messages);
   * }
   * ```
   */
  async getPrompt(name, args) {
    const bridge = this._getBridge();
    if (!bridge?.getPrompt) {
      console.warn("Prompts not supported on this host");
      return null;
    }
    try {
      const result = await bridge.getPrompt(name, args);
      return result;
    } catch (error) {
      console.error("Failed to get prompt:", error);
      return null;
    }
  }
  // ===========================================================================
  // Public API - State (ChatGPT)
  // ===========================================================================
  /**
   * Get current widget state.
   *
   * State is preserved across tool calls in ChatGPT Apps.
   *
   * @returns Current state object
   *
   * @example
   * ```typescript
   * const state = runtime.getState();
   * console.log('Current turn:', state.turn);
   * ```
   */
  getState() {
    const chatgpt = this._getChatGptExtensions();
    if (chatgpt?.getState) {
      return chatgpt.getState();
    }
    return this._state;
  }
  /**
   * Update widget state.
   *
   * Merges new state with existing state.
   *
   * @param state - State updates to apply
   *
   * @example
   * ```typescript
   * runtime.setState({ turn: 'white', moveCount: 10 });
   * ```
   */
  setState(state) {
    const chatgpt = this._getChatGptExtensions();
    const newState = { ...this._state, ...state };
    this._state = newState;
    if (chatgpt?.setState) {
      chatgpt.setState(newState);
    }
  }
  // ===========================================================================
  // Public API - Communication
  // ===========================================================================
  /**
   * Send a follow-up message to the AI.
   *
   * Available on ChatGPT Apps.
   *
   * @param message - Message text
   *
   * @example
   * ```typescript
   * runtime.sendMessage('Show me the next move');
   * ```
   */
  sendMessage(message) {
    const chatgpt = this._getChatGptExtensions();
    if (chatgpt?.sendMessage) {
      chatgpt.sendMessage(message);
    } else {
      console.warn("sendMessage not supported on this host");
    }
  }
  /**
   * Show a notification to the user.
   *
   * Available on MCP-UI hosts.
   *
   * @param level - Notification level
   * @param message - Notification message
   *
   * @example
   * ```typescript
   * runtime.notify('success', 'Move completed!');
   * ```
   */
  notify(level, message) {
    const bridge = this._getBridge();
    if (bridge?.notify) {
      bridge.notify(level, message);
    } else {
      console[level === "error" ? "error" : level === "warning" ? "warn" : "log"](
        `[${level.toUpperCase()}] ${message}`
      );
    }
  }
  /**
   * Open an external URL.
   *
   * @param url - URL to open
   *
   * @example
   * ```typescript
   * runtime.openExternal('https://chess.com/learn');
   * ```
   */
  openExternal(url) {
    const bridge = this._getBridge();
    if (bridge?.openExternal) {
      bridge.openExternal(url);
    } else if (bridge?.openLink) {
      bridge.openLink(url);
    } else {
      window.open(url, "_blank", "noopener,noreferrer");
    }
  }
  /**
   * Send an intent action.
   *
   * Available on MCP-UI hosts.
   *
   * @param action - Intent action name
   * @param data - Intent data
   * @returns Intent result
   *
   * @example
   * ```typescript
   * await runtime.sendIntent('navigate', { route: '/settings' });
   * ```
   */
  async sendIntent(action, data) {
    const bridge = this._getBridge();
    if (!bridge?.sendIntent) {
      console.warn("sendIntent not supported on this host");
      return null;
    }
    try {
      return await bridge.sendIntent(action, data);
    } catch (error) {
      console.error("Failed to send intent:", error);
      return null;
    }
  }
  // ===========================================================================
  // Public API - Tool Context (ChatGPT)
  // ===========================================================================
  /**
   * Get the arguments that were passed when the tool was invoked.
   *
   * Available on ChatGPT Apps.
   *
   * @returns Tool input arguments
   *
   * @example
   * ```typescript
   * const input = runtime.getToolInput();
   * console.log('Tool was called with:', input);
   * ```
   */
  getToolInput() {
    const chatgpt = this._getChatGptExtensions();
    return chatgpt?.toolInput ?? window.openai?.toolInput ?? {};
  }
  /**
   * Get the structured content returned by the tool.
   *
   * Available on ChatGPT Apps.
   *
   * @returns Tool output (structuredContent)
   *
   * @example
   * ```typescript
   * const output = runtime.getToolOutput();
   * console.log('Tool returned:', output);
   * ```
   */
  getToolOutput() {
    const chatgpt = this._getChatGptExtensions();
    return chatgpt?.toolOutput ?? window.openai?.toolOutput;
  }
  /**
   * Get the tool response metadata (_meta payload).
   *
   * This is widget-only data that is never sent to the model.
   *
   * Available on ChatGPT Apps.
   *
   * @returns Tool response metadata
   *
   * @example
   * ```typescript
   * const meta = runtime.getToolResponseMetadata();
   * console.log('Widget session ID:', meta['openai/widgetSessionId']);
   * ```
   */
  getToolResponseMetadata() {
    const chatgpt = this._getChatGptExtensions();
    return chatgpt?.toolResponseMetadata ?? window.openai?.toolResponseMetadata ?? {};
  }
  // ===========================================================================
  // Public API - File Operations (ChatGPT)
  // ===========================================================================
  /**
   * Upload a file and get a file ID.
   *
   * Supported file types: image/png, image/jpeg, image/webp
   *
   * Available on ChatGPT Apps.
   *
   * @param file - File to upload
   * @returns Upload result with file ID, or null if not supported
   *
   * @example
   * ```typescript
   * const input = document.querySelector('input[type="file"]');
   * const file = input.files[0];
   * const result = await runtime.uploadFile(file);
   * if (result) {
   *   console.log('Uploaded file ID:', result.fileId);
   * }
   * ```
   */
  async uploadFile(file) {
    const chatgpt = this._getChatGptExtensions();
    if (chatgpt?.uploadFile) {
      try {
        return await chatgpt.uploadFile(file);
      } catch (error) {
        console.error("Failed to upload file:", error);
        return null;
      }
    }
    if (window.openai?.uploadFile) {
      try {
        return await window.openai.uploadFile(file);
      } catch (error) {
        console.error("Failed to upload file:", error);
        return null;
      }
    }
    console.warn("File upload not supported on this host");
    return null;
  }
  /**
   * Get a temporary download URL for a file.
   *
   * Available on ChatGPT Apps.
   *
   * @param fileId - The file ID to get download URL for
   * @returns Download URL, or null if not supported
   *
   * @example
   * ```typescript
   * const url = await runtime.getFileDownloadUrl('file-123');
   * if (url) {
   *   const img = document.createElement('img');
   *   img.src = url;
   * }
   * ```
   */
  async getFileDownloadUrl(fileId) {
    const chatgpt = this._getChatGptExtensions();
    if (chatgpt?.getFileDownloadUrl) {
      try {
        const result = await chatgpt.getFileDownloadUrl(fileId);
        return result.downloadUrl;
      } catch (error) {
        console.error("Failed to get file download URL:", error);
        return null;
      }
    }
    if (window.openai?.getFileDownloadUrl) {
      try {
        const result = await window.openai.getFileDownloadUrl({ fileId });
        return result.downloadUrl;
      } catch (error) {
        console.error("Failed to get file download URL:", error);
        return null;
      }
    }
    console.warn("File download not supported on this host");
    return null;
  }
  // ===========================================================================
  // Public API - Display Modes (ChatGPT)
  // ===========================================================================
  /**
   * Request a display mode change.
   *
   * Available on ChatGPT Apps. On mobile, PiP may be coerced to fullscreen.
   *
   * @param mode - The display mode to request
   * @returns Whether the request was successful
   *
   * @example
   * ```typescript
   * // Go fullscreen for a better experience
   * const success = await runtime.requestDisplayMode('fullscreen');
   * if (success) {
   *   console.log('Now in fullscreen mode');
   * }
   * ```
   */
  async requestDisplayMode(mode) {
    const chatgpt = this._getChatGptExtensions();
    if (chatgpt?.requestDisplayMode) {
      try {
        await chatgpt.requestDisplayMode(mode);
        return true;
      } catch (error) {
        console.error("Failed to request display mode:", error);
        return false;
      }
    }
    if (window.openai?.requestDisplayMode) {
      try {
        await window.openai.requestDisplayMode({ mode });
        return true;
      } catch (error) {
        console.error("Failed to request display mode:", error);
        return false;
      }
    }
    console.warn("Display mode changes not supported on this host");
    return false;
  }
  /**
   * Close the widget.
   *
   * Available on ChatGPT Apps.
   *
   * @example
   * ```typescript
   * // Close when user clicks "Done"
   * doneButton.onclick = () => runtime.requestClose();
   * ```
   */
  requestClose() {
    const chatgpt = this._getChatGptExtensions();
    if (chatgpt?.requestClose) {
      chatgpt.requestClose();
    } else if (window.openai?.requestClose) {
      window.openai.requestClose();
    } else {
      console.warn("Widget close not supported on this host");
    }
  }
  /**
   * Report the widget's intrinsic height to avoid scroll clipping.
   *
   * Available on ChatGPT Apps.
   *
   * @param height - Height in pixels
   *
   * @example
   * ```typescript
   * // Report height after content changes
   * const height = document.body.scrollHeight;
   * runtime.notifyIntrinsicHeight(height);
   * ```
   */
  notifyIntrinsicHeight(height) {
    const chatgpt = this._getChatGptExtensions();
    if (chatgpt?.notifyIntrinsicHeight) {
      chatgpt.notifyIntrinsicHeight(height);
    } else if (window.openai?.notifyIntrinsicHeight) {
      window.openai.notifyIntrinsicHeight(height);
    }
  }
  /**
   * Set the URL for the "Open in App" button in fullscreen mode.
   *
   * Available on ChatGPT Apps.
   *
   * @param href - URL to open
   *
   * @example
   * ```typescript
   * runtime.setOpenInAppUrl('https://myapp.com/game/123');
   * ```
   */
  setOpenInAppUrl(href) {
    const chatgpt = this._getChatGptExtensions();
    if (chatgpt?.setOpenInAppUrl) {
      chatgpt.setOpenInAppUrl(href);
    } else if (window.openai?.setOpenInAppUrl) {
      window.openai.setOpenInAppUrl({ href });
    }
  }
  // ===========================================================================
  // Public API - Environment Context (ChatGPT)
  // ===========================================================================
  /**
   * Get the current theme setting.
   *
   * @returns 'light' or 'dark'
   *
   * @example
   * ```typescript
   * const theme = runtime.theme;
   * document.body.classList.add(`theme-${theme}`);
   * ```
   */
  get theme() {
    const chatgpt = this._getChatGptExtensions();
    return chatgpt?.theme ?? window.openai?.theme ?? "light";
  }
  /**
   * Get the current locale.
   *
   * @returns Locale string (e.g., 'en-US')
   *
   * @example
   * ```typescript
   * const locale = runtime.locale;
   * const formatter = new Intl.NumberFormat(locale);
   * ```
   */
  get locale() {
    const chatgpt = this._getChatGptExtensions();
    return chatgpt?.locale ?? window.openai?.locale ?? "en-US";
  }
  /**
   * Get the current display mode.
   *
   * @returns 'inline', 'pip', or 'fullscreen'
   */
  get currentDisplayMode() {
    const chatgpt = this._getChatGptExtensions();
    return chatgpt?.displayMode ?? window.openai?.displayMode ?? "inline";
  }
  /**
   * Get the maximum height available for the widget.
   *
   * @returns Height in pixels, or undefined if not available
   */
  get maxHeight() {
    const chatgpt = this._getChatGptExtensions();
    return chatgpt?.maxHeight ?? window.openai?.maxHeight;
  }
  /**
   * Get the safe area insets.
   *
   * @returns Safe area insets, or undefined if not available
   */
  get safeArea() {
    const chatgpt = this._getChatGptExtensions();
    return chatgpt?.safeArea ?? window.openai?.safeArea;
  }
  /**
   * Get the widget view type.
   *
   * @returns 'default' or 'compact'
   */
  get view() {
    const chatgpt = this._getChatGptExtensions();
    return chatgpt?.view ?? window.openai?.view ?? "default";
  }
  /**
   * Get the user agent string of the host.
   *
   * @returns User agent string, or undefined if not available
   */
  get userAgent() {
    const chatgpt = this._getChatGptExtensions();
    return chatgpt?.userAgent ?? window.openai?.userAgent;
  }
  // ===========================================================================
  // Public API - Events
  // ===========================================================================
  /**
   * Subscribe to runtime events.
   *
   * @param event - Event name
   * @param handler - Event handler
   * @returns Unsubscribe function
   *
   * @example
   * ```typescript
   * const unsubscribe = runtime.on('stateUpdate', (state) => {
   *   console.log('State updated:', state);
   * });
   *
   * // Later: unsubscribe();
   * ```
   */
  on(event, handler) {
    if (!this._eventHandlers.has(event)) {
      this._eventHandlers.set(event, /* @__PURE__ */ new Set());
    }
    this._eventHandlers.get(event).add(handler);
    return () => {
      this._eventHandlers.get(event)?.delete(handler);
    };
  }
  /**
   * Subscribe to an event once.
   *
   * @param event - Event name
   * @param handler - Event handler
   */
  once(event, handler) {
    const wrapper = ((data) => {
      this._eventHandlers.get(event)?.delete(wrapper);
      handler(data);
    });
    this.on(event, wrapper);
  }
  _emit(event, data) {
    this._eventHandlers.get(event)?.forEach((handler) => {
      try {
        handler(data);
      } catch (error) {
        console.error(`Error in ${event} handler:`, error);
      }
    });
  }
};

// src/transport.ts
function isJsonRpcId(id) {
  return typeof id === "number" || typeof id === "string";
}
var PostMessageTransport = class {
  constructor(options) {
    this._nextId = 1;
    this._pending = /* @__PURE__ */ new Map();
    this._messageHandler = null;
    this._notificationHandler = null;
    this._requestHandler = null;
    /**
     * Set by `destroy()`. A request handler that settles afterwards posts
     * nothing, so a reply never reaches the next document loaded in the same
     * frame (an iframe's window persists across `srcdoc` loads).
     */
    this._destroyed = false;
    this._targetWindow = options.targetWindow;
    this._targetOrigin = options.targetOrigin;
    this._timeout = options.timeout ?? 3e4;
    this._onSend = options.onSend;
    this._messageHandler = this._handleMessage.bind(this);
    window.addEventListener("message", this._messageHandler);
  }
  /**
   * Send a JSON-RPC request and wait for the response.
   *
   * @param method - The RPC method name (e.g., 'tools/call')
   * @param params - Optional parameters for the method
   * @returns A promise that resolves with the result or rejects on error/timeout
   */
  send(method, params) {
    const id = this._nextId++;
    const request = {
      jsonrpc: "2.0",
      id,
      method,
      params
    };
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this._pending.delete(id);
        reject(new Error(`JSON-RPC request '${method}' timed out after ${this._timeout}ms`));
      }, this._timeout);
      this._pending.set(id, { resolve, reject, timer });
      this._post(request);
    });
  }
  /**
   * Send a JSON-RPC response to an incoming request.
   *
   * @param id - The request ID to respond to
   * @param result - The result value (mutually exclusive with error)
   * @param error - The error value (mutually exclusive with result)
   */
  respond(id, result, error) {
    const response = {
      jsonrpc: "2.0",
      id
    };
    if (error) {
      response.error = error;
    } else {
      response.result = result;
    }
    this._post(response);
  }
  /**
   * Send a JSON-RPC notification (fire-and-forget, no response expected).
   *
   * @param method - The notification method name
   * @param params - Optional notification parameters
   */
  notify(method, params) {
    const notification = {
      jsonrpc: "2.0",
      method,
      params
    };
    this._post(notification);
  }
  /**
   * Set a handler for incoming JSON-RPC notifications (messages without an id).
   *
   * @param handler - Function called with the notification method and params
   */
  onNotification(handler) {
    this._notificationHandler = handler;
  }
  /**
   * Set a handler for incoming JSON-RPC requests (messages with an id and method).
   * The handler should return a promise that resolves with the result.
   *
   * @param handler - Async function that processes the request and returns a result
   */
  onRequest(handler) {
    this._requestHandler = handler;
  }
  /**
   * Clean up event listeners and reject all pending requests.
   */
  destroy() {
    this._destroyed = true;
    if (this._messageHandler) {
      window.removeEventListener("message", this._messageHandler);
      this._messageHandler = null;
    }
    for (const [id, pending] of this._pending) {
      clearTimeout(pending.timer);
      pending.reject(new Error("Transport destroyed"));
      this._pending.delete(id);
    }
    this._notificationHandler = null;
    this._requestHandler = null;
  }
  // ===========================================================================
  // Private
  // ===========================================================================
  _post(message) {
    if (this._onSend) {
      try {
        this._onSend(message);
      } catch (err) {
        console.error("[PostMessageTransport] onSend hook threw:", err);
      }
    }
    this._targetWindow.postMessage(message, this._targetOrigin);
  }
  _handleMessage(event) {
    if (event.source !== this._targetWindow) {
      return;
    }
    if (this._targetOrigin !== "*" && event.origin !== this._targetOrigin && event.origin !== "null") {
      return;
    }
    const data = event.data;
    if (!data || data.jsonrpc !== "2.0") {
      return;
    }
    if (isJsonRpcId(data.id) && !data.method) {
      this._handleResponse(data);
      return;
    }
    if (isJsonRpcId(data.id) && typeof data.method === "string") {
      this._handleIncomingRequest(data);
      return;
    }
    if (typeof data.method === "string" && data.id === void 0) {
      if (this._notificationHandler) {
        this._notificationHandler(data.method, data.params);
      }
    }
  }
  _handleResponse(response) {
    const id = response.id;
    if (typeof id !== "number") {
      return;
    }
    const pending = this._pending.get(id);
    if (!pending) {
      return;
    }
    clearTimeout(pending.timer);
    this._pending.delete(id);
    if (response.error) {
      pending.reject(new Error(response.error.message));
    } else {
      pending.resolve(response.result);
    }
  }
  _handleIncomingRequest(request) {
    if (!this._requestHandler) {
      this.respond(request.id, void 0, {
        code: -32601,
        message: `Method not found: ${request.method}`
      });
      return;
    }
    this._requestHandler(request.method, request.params).then((result) => {
      if (this._destroyed) {
        return;
      }
      this.respond(request.id, result);
    }).catch((err) => {
      if (this._destroyed) {
        return;
      }
      const message = err instanceof Error ? err.message : String(err);
      this.respond(request.id, void 0, {
        code: -32e3,
        message
      });
    });
  }
};

// src/app.ts
var _App = class _App {
  constructor(options) {
    this._transport = null;
    this._hostContext = void 0;
    this._connected = false;
    // Lifecycle callbacks (setter-based, matching MCP Apps spec)
    this.ontoolinput = null;
    this.ontoolresult = null;
    this.ontoolcancelled = null;
    this.onhostcontextchanged = null;
    this.onteardown = null;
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
  async connect() {
    if (this._connected) {
      return;
    }
    if (typeof window === "undefined") {
      console.warn("[App] No window object -- running outside browser. Skipping connect.");
      return;
    }
    const targetOrigin = this._resolveTargetOrigin();
    this._transport = new PostMessageTransport({
      targetWindow: window.parent,
      targetOrigin,
      timeout: 3e4
    });
    this._transport.onNotification((method, params) => {
      this._handleNotification(method, params);
    });
    try {
      const result = await Promise.race([
        this._transport.send("ui/initialize", {
          appInfo: { name: this._name, version: this._version },
          appCapabilities: this._capabilities,
          protocolVersion: _App.PROTOCOL_VERSION
        }),
        new Promise((resolve) => setTimeout(() => resolve(null), 2e3))
      ]);
      if (result && typeof result === "object") {
        const r = result;
        this._hostContext = r.hostContext ?? result;
        this._transport.notify("ui/notifications/initialized");
      } else {
        console.warn(
          "[App] Host did not respond to ui/initialize within 2s. Running in standalone mode (no host bridge)."
        );
      }
    } catch (err) {
      console.warn("[App] ui/initialize failed:", err);
    }
    this._connected = true;
  }
  /**
   * Call a server-side MCP tool through the host bridge.
   *
   * @param params - Tool name and optional arguments
   * @returns The tool call result
   */
  async callServerTool(params) {
    if (!this._transport) {
      console.warn("[App] Not connected. Call connect() first.");
      return _App._errorResult("App is not connected to a host. Call connect() first.");
    }
    try {
      const result = await this._transport.send("tools/call", {
        name: params.name,
        arguments: params.arguments
      });
      return result ?? { content: [] };
    } catch (err) {
      console.error("[App] callServerTool failed:", err);
      return _App._errorResult(String(err?.message ?? err));
    }
  }
  /**
   * Send a follow-up message to the AI conversation.
   *
   * @param params - Message parameters
   */
  async sendMessage(params) {
    if (!this._transport) {
      console.warn("[App] Not connected. Call connect() first.");
      return;
    }
    try {
      await this._transport.send("ui/message", params);
    } catch (err) {
      console.warn("[App] sendMessage not supported by host:", err);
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
  async updateModelContext(params) {
    if (!this._transport) {
      console.warn("[App] Not connected. Call connect() first.");
      return;
    }
    await this._transport.send("ui/update-model-context", params);
  }
  /**
   * Open an external URL via the host.
   *
   * @param params - URL parameters
   */
  async openLink(params) {
    if (!this._transport) {
      console.warn("[App] Not connected. Call connect() first.");
      return;
    }
    try {
      await this._transport.send("ui/openLink", params);
    } catch (err) {
      console.warn("[App] openLink not supported by host:", err);
    }
  }
  /**
   * Send a log entry to the host for debugging.
   *
   * @param params - Log parameters
   */
  sendLog(params) {
    if (!this._transport) {
      return;
    }
    this._transport.notify("ui/log", params);
  }
  /**
   * Get the host context received during initialization.
   *
   * @returns The host context or undefined if not yet initialized
   */
  getHostContext() {
    return this._hostContext;
  }
  /**
   * Whether the App is connected to a host.
   */
  get connected() {
    return this._connected;
  }
  /**
   * The app name.
   */
  get name() {
    return this._name;
  }
  /**
   * The app version.
   */
  get version() {
    return this._version;
  }
  /**
   * Disconnect from the host and clean up resources.
   */
  destroy() {
    if (this.onteardown) {
      this.onteardown();
    }
    if (this._transport) {
      this._transport.destroy();
      this._transport = null;
    }
    this._connected = false;
    this._hostContext = void 0;
  }
  /** A tool result that carries `message` as its only text content. */
  static _errorResult(message) {
    return { content: [{ type: "text", text: message }], isError: true };
  }
  _normalizeMethod(method) {
    return _App._METHOD_ALIASES[method] ?? method;
  }
  _resolveTargetOrigin() {
    if (window.origin === "null" || window.location.origin === "null") {
      return "*";
    }
    try {
      if (document.referrer) {
        const url = new URL(document.referrer);
        return url.origin;
      }
    } catch {
    }
    return window.location.origin;
  }
  _handleNotification(method, params) {
    const normalized = this._normalizeMethod(method);
    switch (normalized) {
      case "ui/toolInput":
        if (this.ontoolinput && params) {
          this.ontoolinput(params);
        }
        break;
      case "ui/toolResult":
        if (this.ontoolresult && params) {
          this.ontoolresult(params);
        }
        break;
      case "ui/toolCancelled":
        if (this.ontoolcancelled) {
          this.ontoolcancelled();
        }
        break;
      case "ui/hostContextChanged":
        if (params) {
          this._hostContext = params;
          if (this.onhostcontextchanged) {
            this.onhostcontextchanged(this._hostContext);
          }
        }
        break;
      case "ui/teardown":
        this.destroy();
        break;
    }
  }
};
/**
 * MCP Apps protocol version aligned with @modelcontextprotocol/ext-apps@1.2.2.
 */
_App.PROTOCOL_VERSION = "2026-01-26";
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
_App._METHOD_ALIASES = {
  "ui/notifications/tool-result": "ui/toolResult",
  "ui/notifications/tool-input": "ui/toolInput",
  "ui/notifications/tool-input-partial": "ui/toolInputPartial",
  "ui/notifications/tool-cancelled": "ui/toolCancelled",
  "ui/notifications/host-context-changed": "ui/hostContextChanged"
};
var App = _App;

// src/app-bridge.ts
function externalLinkHref(url) {
  if (typeof url !== "string") {
    return null;
  }
  let parsed;
  try {
    parsed = new URL(url);
  } catch {
    return null;
  }
  if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
    return null;
  }
  return parsed.href;
}
var AppBridge = class {
  constructor(options) {
    this._transport = null;
    this._initialized = false;
    this._iframe = options.iframe;
    this._toolCallHandler = options.toolCallHandler;
    this._origin = options.origin ?? window.location.origin;
    this._hostContext = options.hostContext ?? {};
    this._onModelContext = options.onModelContext;
    this._onSend = options.onSend;
  }
  /**
   * Start listening for messages from the widget iframe.
   *
   * Sets up the PostMessageTransport and registers request handlers for
   * the MCP Apps protocol methods (ui/initialize, tools/call, etc.).
   */
  initialize() {
    if (this._initialized) {
      return;
    }
    const contentWindow = this._iframe.contentWindow;
    if (!contentWindow) {
      console.error("[AppBridge] iframe has no contentWindow. Is it attached to the DOM?");
      return;
    }
    this._transport = new PostMessageTransport({
      targetWindow: contentWindow,
      targetOrigin: this._origin,
      onSend: this._onSend
    });
    this._transport.onRequest(async (method, params) => {
      return this._handleRequest(method, params);
    });
    this._initialized = true;
  }
  /**
   * Send a tool input notification to the widget.
   *
   * @param params - The tool input arguments
   */
  sendToolInput(params) {
    if (!this._transport) {
      console.warn("[AppBridge] Not initialized.");
      return;
    }
    this._transport.notify("ui/toolInput", params);
  }
  /**
   * Send a tool result notification to the widget.
   *
   * @param result - The tool call result
   */
  sendToolResult(result) {
    if (!this._transport) {
      console.warn("[AppBridge] Not initialized.");
      return;
    }
    this._transport.notify("ui/toolResult", result);
  }
  /**
   * Send a host context changed notification to the widget.
   *
   * @param ctx - The updated host context
   */
  sendHostContextChanged(ctx) {
    this._hostContext = ctx;
    if (!this._transport) {
      console.warn("[AppBridge] Not initialized.");
      return;
    }
    this._transport.notify("ui/hostContextChanged", ctx);
  }
  /**
   * Send a teardown notification to the widget.
   */
  sendTeardown() {
    if (!this._transport) {
      return;
    }
    this._transport.notify("ui/teardown");
  }
  /**
   * Whether the bridge has been initialized.
   */
  get initialized() {
    return this._initialized;
  }
  /**
   * The current host context.
   */
  get hostContext() {
    return this._hostContext;
  }
  /**
   * Clean up event listeners and transport.
   */
  destroy() {
    this.sendTeardown();
    if (this._transport) {
      this._transport.destroy();
      this._transport = null;
    }
    this._initialized = false;
  }
  // ===========================================================================
  // Private
  // ===========================================================================
  _notifyModelContext(params) {
    if (!this._onModelContext) {
      return;
    }
    try {
      this._onModelContext(params);
    } catch (err) {
      console.error("[AppBridge] onModelContext hook threw:", err);
    }
  }
  async _handleRequest(method, params) {
    switch (method) {
      case "ui/initialize":
        return {
          protocolVersion: "2026-01-26",
          hostInfo: {
            name: "mcp-preview",
            version: "0.1.0"
          },
          hostCapabilities: {
            callTool: true,
            sendMessage: true,
            updateModelContext: {},
            openLink: true
          },
          hostContext: this._hostContext
        };
      case "tools/call": {
        const name = params?.name;
        const args = params?.arguments;
        if (!name) {
          throw new Error('tools/call requires a "name" parameter');
        }
        return await this._toolCallHandler(name, args);
      }
      case "ui/message":
      case "ui/sendMessage":
        console.log("[AppBridge] Widget sent message:", params);
        return {};
      case "ui/update-model-context":
        console.log("[AppBridge] Widget updated model context:", params);
        this._notifyModelContext(params ?? {});
        return {};
      case "ui/openLink": {
        const href = externalLinkHref(params?.url);
        if (href === null) {
          throw new Error("ui/openLink refused: only http and https URLs are opened");
        }
        window.open(href, "_blank", "noopener,noreferrer");
        return {};
      }
      default:
        throw new Error(`Unknown method: ${method}`);
    }
  }
};

// src/compat.ts
var deprecationWarned = false;
function unwrapToolResult(result) {
  if (result.isError) {
    const errorText = firstTextOf(result.content) ?? "Unknown error";
    return { success: false, error: errorText };
  }
  const textItem = result.content?.find(
    (c) => c.type === "text" && typeof c.text === "string"
  );
  if (textItem) {
    try {
      return JSON.parse(textItem.text);
    } catch {
      return textItem.text;
    }
  }
  return result.content ?? result.structuredContent;
}
function buildChatGptExtensions() {
  if (typeof window === "undefined" || !window.openai) {
    return void 0;
  }
  const openai = window.openai;
  return {
    getState: () => openai.widgetState ?? {},
    setState: (state) => {
      openai.setWidgetState?.(state);
    },
    sendMessage: (message) => {
      openai.sendFollowUpMessage?.({ prompt: message });
    },
    uploadFile: async (file) => {
      if (!openai.uploadFile) {
        throw new Error("uploadFile not available");
      }
      return openai.uploadFile(file);
    },
    getFileDownloadUrl: async (fileId) => {
      if (!openai.getFileDownloadUrl) {
        throw new Error("getFileDownloadUrl not available");
      }
      return openai.getFileDownloadUrl({ fileId });
    },
    requestDisplayMode: async (mode) => {
      if (!openai.requestDisplayMode) {
        throw new Error("requestDisplayMode not available");
      }
      await openai.requestDisplayMode({ mode });
    },
    requestClose: () => {
      openai.requestClose?.();
    },
    notifyIntrinsicHeight: (height) => {
      openai.notifyIntrinsicHeight?.(height);
    },
    setOpenInAppUrl: (href) => {
      openai.setOpenInAppUrl?.({ href });
    },
    get toolInput() {
      return openai.toolInput;
    },
    get toolOutput() {
      return openai.toolOutput;
    },
    get toolResponseMetadata() {
      return openai.toolResponseMetadata;
    },
    get theme() {
      return openai.theme;
    },
    get locale() {
      return openai.locale;
    },
    get displayMode() {
      return openai.displayMode;
    },
    get maxHeight() {
      return openai.maxHeight;
    },
    get safeArea() {
      return openai.safeArea;
    },
    get view() {
      return openai.view;
    },
    get userAgent() {
      return openai.userAgent;
    }
  };
}
function installCompat(app) {
  if (typeof window === "undefined") {
    return;
  }
  const warnDeprecation = () => {
    if (!deprecationWarned) {
      deprecationWarned = true;
      console.warn(
        "[widget-runtime] window.mcpBridge is deprecated. Use `import { App } from 'widget-runtime.js'` instead."
      );
    }
  };
  const getCtx = () => app.getHostContext() ?? {};
  const chatgptExt = buildChatGptExtensions();
  const extensions = {};
  if (chatgptExt) {
    extensions.chatgpt = chatgptExt;
  }
  const mcpBridge = {
    // Standard MCP methods (root level)
    callTool: async (name, args) => {
      warnDeprecation();
      const result = await app.callServerTool({ name, arguments: args });
      return unwrapToolResult(result);
    },
    openExternal: (url) => {
      warnDeprecation();
      app.openLink({ url });
    },
    openLink: (url) => {
      warnDeprecation();
      app.openLink({ url });
    },
    // Host-specific extensions namespace
    extensions,
    // Legacy flat methods for backward compat (deprecated)
    getState: () => {
      warnDeprecation();
      return chatgptExt?.getState() ?? {};
    },
    setState: (state) => {
      warnDeprecation();
      chatgptExt?.setState(state);
    },
    sendMessage: (message) => {
      warnDeprecation();
      if (chatgptExt) {
        chatgptExt.sendMessage(message);
      } else {
        app.sendMessage({ message });
      }
    },
    get theme() {
      return chatgptExt?.theme ?? getCtx().theme;
    },
    get locale() {
      return chatgptExt?.locale ?? getCtx().locale;
    },
    get displayMode() {
      return chatgptExt?.displayMode ?? getCtx().displayMode;
    }
  };
  window.mcpBridge = mcpBridge;
  window.openai = {
    callTool: mcpBridge.callTool,
    setWidgetState: mcpBridge.setState,
    sendFollowUpMessage: (options) => {
      warnDeprecation();
      app.sendMessage({ message: options.prompt });
    },
    openExternal: (options) => {
      warnDeprecation();
      app.openLink({ url: options.href });
    }
  };
}

// src/types.ts
var SET_GLOBALS_EVENT_TYPE = "openai:set_globals";
export {
  App,
  AppBridge,
  PostMessageTransport,
  SET_GLOBALS_EVENT_TYPE,
  WidgetRuntime,
  createMessageId,
  debounce,
  WidgetRuntime as default,
  detectHost,
  getBridge,
  installCompat,
  isChatGPT,
  isMcpApps,
  isMcpUI,
  isWidget,
  log,
  mergeState,
  serializeState,
  throttle,
  waitForBridge
};
