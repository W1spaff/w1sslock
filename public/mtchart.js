'use strict';
// Candlestick chart on <canvas>: zoom (wheel / pinch / buttons), horizontal scrolling (drag / swipe),
// price and time scales, bid/ask lines, open-position entry lines, Stop Loss / Take Profit and pending-order lines,
// crosshair with OHLC. No libraries.
class MTChart {
  constructor(canvas) {
    this.c = canvas;
    this.ctx = canvas.getContext('2d');
    this.bars = [];
    this.digits = 2;
    this.tf = 60;
    this.barW = 8;        // pixels per bar (zoom)
    this.offset = 0;      // bars scrolled away from the newest one
    this.lines = [];
    this.bid = null; this.ask = null;
    this.hover = null;
    this.pointers = new Map();
    this.colors = { bg: '#0b0d12', grid: '#1a1f29', text: '#8a93a3', up: '#22c55e', down: '#ef4444', bid: '#9ca3af', ask: '#ef4444', cross: '#5b6473' };
    this._bind();
    new ResizeObserver(() => this.draw()).observe(canvas);
  }

  setData(bars, digits, tfSeconds, keepView) {
    this.bars = bars.map(b => b.slice());
    this.digits = digits;
    this.tf = tfSeconds;
    if (!keepView) { this.offset = 0; this.barW = 8; }
    this.draw();
  }

  // Live price: update the newest candle (charts are drawn by the Bid price, like MetaTrader)
  setQuote(bid, ask) {
    this.bid = bid; this.ask = ask;
    if (bid == null || !this.bars.length) return this.draw();
    const now = Math.floor(Date.now() / 1000);
    const start = now - (now % this.tf);
    const last = this.bars[this.bars.length - 1];
    if (this.tf <= 14400 && start > last[0]) this.bars.push([start, bid, bid, bid, bid]);
    else { last[2] = Math.max(last[2], bid); last[3] = Math.min(last[3], bid); last[4] = bid; }
    this.draw();
  }

  setLines(lines) { this.lines = lines; this.draw(); }

  zoom(f) { this.barW = Math.min(40, Math.max(2, this.barW * f)); this.draw(); }

  // ------------------------------------------------------------ drawing
  draw() {
    const c = this.c, dpr = window.devicePixelRatio || 1;
    const W = c.clientWidth, H = c.clientHeight;
    if (!W || !H) return;
    if (c.width !== Math.round(W * dpr) || c.height !== Math.round(H * dpr)) { c.width = Math.round(W * dpr); c.height = Math.round(H * dpr); }
    const x = this.ctx;
    x.setTransform(dpr, 0, 0, dpr, 0, 0);
    x.fillStyle = this.colors.bg; x.fillRect(0, 0, W, H);
    const PS = 64, TS = 20;               // price scale width, time scale height
    const cw = W - PS, ch = H - TS;
    this.geom = { W, H, PS, TS, cw, ch };
    if (!this.bars.length) return;

    const n = this.bars.length;
    const maxOff = Math.max(0, n - 5);
    this.offset = Math.max(-Math.floor(cw / this.barW / 3), Math.min(this.offset, maxOff));
    const visible = Math.ceil(cw / this.barW);
    const lastIdx = n - 1 - Math.floor(this.offset);
    const firstIdx = Math.max(0, lastIdx - visible + 2);
    const shift = (this.offset - Math.floor(this.offset)) * this.barW;
    const xOf = i => cw - (lastIdx - i + 1.5) * this.barW + shift;
    this.xOf = xOf; this.firstIdx = firstIdx; this.lastIdx = lastIdx;

    let lo = Infinity, hi = -Infinity;
    for (let i = firstIdx; i <= Math.min(lastIdx, n - 1); i++) { lo = Math.min(lo, this.bars[i][3]); hi = Math.max(hi, this.bars[i][2]); }
    if (!isFinite(lo)) { const b = this.bars[n - 1]; lo = b[3]; hi = b[2]; }
    if (this.offset <= 1 && this.ask != null) { hi = Math.max(hi, this.ask); lo = Math.min(lo, this.bid); }
    const span0 = hi - lo || Math.abs(hi) * 0.001 || 1;
    // position / order lines join the scale when they are reasonably close
    this.lines.forEach(l => { if (l.price > lo - span0 && l.price < hi + span0) { lo = Math.min(lo, l.price); hi = Math.max(hi, l.price); } });
    const pad = (hi - lo || span0) * 0.08;
    lo -= pad; hi += pad;
    const yOf = p => ch - (p - lo) / (hi - lo) * ch;
    this.yOf = yOf; this.pOf = y => lo + (ch - y) / ch * (hi - lo);

    // grid + price scale
    x.font = '11px -apple-system, Segoe UI, sans-serif';
    x.textBaseline = 'middle';
    const step = niceStep((hi - lo) / Math.max(3, Math.floor(ch / 48)));
    x.strokeStyle = this.colors.grid; x.lineWidth = 1;
    for (let p = Math.ceil(lo / step) * step; p < hi; p += step) {
      const y = Math.round(yOf(p)) + 0.5;
      x.beginPath(); x.moveTo(0, y); x.lineTo(cw, y); x.stroke();
      x.fillStyle = this.colors.text; x.fillText(this.fmt(p), cw + 6, y);
    }
    // time scale
    const every = Math.max(1, Math.ceil(90 / this.barW));
    x.textBaseline = 'top'; x.textAlign = 'center';
    for (let i = firstIdx; i <= Math.min(lastIdx, n - 1); i++) {
      if (i % every) continue;
      const px = xOf(i);
      x.strokeStyle = this.colors.grid; x.beginPath(); x.moveTo(Math.round(px) + 0.5, 0); x.lineTo(Math.round(px) + 0.5, ch); x.stroke();
      x.fillStyle = this.colors.text; x.fillText(this.timeLabel(this.bars[i][0]), px, ch + 4);
    }
    x.textAlign = 'left';

    // candles
    const bw = Math.max(1, Math.floor(this.barW * 0.7));
    for (let i = firstIdx; i <= Math.min(lastIdx, n - 1); i++) {
      const [, o, h, l, cl] = this.bars[i];
      const px = Math.round(xOf(i));
      const up = cl >= o;
      x.strokeStyle = x.fillStyle = up ? this.colors.up : this.colors.down;
      x.beginPath(); x.moveTo(px + 0.5, yOf(h)); x.lineTo(px + 0.5, yOf(l)); x.stroke();
      const y1 = yOf(Math.max(o, cl)), y2 = yOf(Math.min(o, cl));
      x.fillRect(px - Math.floor(bw / 2), y1, bw, Math.max(1, y2 - y1));
    }

    // order / position lines, then bid / ask
    this.lines.forEach(l => this.hline(l.price, l.color, l.label, l.dash, lo, hi));
    if (this.ask != null) this.hline(this.ask, this.colors.ask, null, [], lo, hi, true);
    if (this.bid != null) this.hline(this.bid, this.colors.bid, null, [], lo, hi, true);

    // crosshair + OHLC of the bar under the cursor
    if (this.hover) {
      const { mx, my } = this.hover;
      if (mx < cw && my < ch) {
        x.setLineDash([3, 3]); x.strokeStyle = this.colors.cross;
        x.beginPath(); x.moveTo(0, my + 0.5); x.lineTo(cw, my + 0.5); x.moveTo(mx + 0.5, 0); x.lineTo(mx + 0.5, ch); x.stroke();
        x.setLineDash([]);
        this.tag(this.fmt(this.pOf(my)), my, '#374151');
        const i = Math.round(lastIdx + 1.5 - (cw + shift - mx) / this.barW);
        const b = this.bars[i];
        if (b) {
          x.fillStyle = this.colors.text; x.textBaseline = 'top';
          x.fillText(`${this.timeLabel(b[0], true)}  O ${this.fmt(b[1])}  H ${this.fmt(b[2])}  L ${this.fmt(b[3])}  C ${this.fmt(b[4])}`, 6, 6);
        }
      }
    }
  }

  hline(p, color, label, dash, lo, hi, isPrice) {
    const { cw } = this.geom, x = this.ctx;
    let y = this.yOf(p), off = false;
    if (p < lo || p > hi) { off = true; y = p > hi ? 8 : this.geom.ch - 8; }
    if (!off) {
      x.strokeStyle = color; x.setLineDash(dash || []); x.lineWidth = 1;
      x.beginPath(); x.moveTo(0, Math.round(y) + 0.5); x.lineTo(cw, Math.round(y) + 0.5); x.stroke(); x.setLineDash([]);
    }
    if (label) {
      x.font = '11px -apple-system, Segoe UI, sans-serif'; x.textBaseline = 'bottom';
      const t = (off ? (p > hi ? '▲ ' : '▼ ') : '') + label;
      const w = x.measureText(t).width + 8;
      x.fillStyle = 'rgba(11,13,18,.85)'; x.fillRect(4, y - 15, w, 14);
      x.fillStyle = color; x.fillText(t, 8, y - 2);
    }
    if (!off || isPrice) this.tag(this.fmt(p), y, color);
  }

  tag(text, y, color) {
    const { cw, PS } = this.geom, x = this.ctx;
    x.fillStyle = color; x.fillRect(cw, y - 8, PS, 16);
    x.fillStyle = '#fff'; x.textBaseline = 'middle'; x.font = '11px -apple-system, Segoe UI, sans-serif';
    x.fillText(text, cw + 6, y);
  }

  fmt(p) { return p.toFixed(this.digits); }

  timeLabel(t, full) {
    const d = new Date(t * 1000), z = v => String(v).padStart(2, '0');
    const hm = `${z(d.getHours())}:${z(d.getMinutes())}`, dm = `${z(d.getDate())}.${z(d.getMonth() + 1)}`;
    if (full) return `${d.getFullYear()}.${z(d.getMonth() + 1)}.${z(d.getDate())} ${hm}`;
    if (this.tf >= 604800) return `${z(d.getMonth() + 1)}.${d.getFullYear()}`;
    if (this.tf >= 86400) return dm;
    return d.getHours() === 0 && d.getMinutes() === 0 ? dm : hm;
  }

  // ------------------------------------------------------------ interaction
  _bind() {
    const c = this.c;
    c.addEventListener('wheel', e => { e.preventDefault(); if (e.ctrlKey || Math.abs(e.deltaY) > Math.abs(e.deltaX)) this.zoom(e.deltaY < 0 ? 1.12 : 1 / 1.12); else { this.offset -= e.deltaX / this.barW; this.draw(); } }, { passive: false });
    c.addEventListener('pointerdown', e => { c.setPointerCapture(e.pointerId); this.pointers.set(e.pointerId, { x: e.offsetX, y: e.offsetY }); this.pinch = null; });
    c.addEventListener('pointermove', e => {
      const prev = this.pointers.get(e.pointerId);
      if (prev && this.pointers.size === 1) {
        this.offset += (e.offsetX - prev.x) / this.barW;
        this.pointers.set(e.pointerId, { x: e.offsetX, y: e.offsetY });
        this.hover = null;
      } else if (prev && this.pointers.size === 2) {
        this.pointers.set(e.pointerId, { x: e.offsetX, y: e.offsetY });
        const [a, b] = [...this.pointers.values()];
        const dist = Math.abs(a.x - b.x);
        if (this.pinch) this.barW = Math.min(40, Math.max(2, this.barW * dist / this.pinch));
        this.pinch = dist || this.pinch;
      } else if (e.pointerType === 'mouse') {
        this.hover = { mx: e.offsetX, my: e.offsetY };
      }
      this.draw();
    });
    const up = e => { this.pointers.delete(e.pointerId); if (this.pointers.size < 2) this.pinch = null; };
    c.addEventListener('pointerup', up);
    c.addEventListener('pointercancel', up);
    c.addEventListener('pointerleave', () => { this.hover = null; this.draw(); });
    c.addEventListener('dblclick', () => { this.offset = 0; this.barW = 8; this.draw(); });
  }
}

function niceStep(raw) {
  const p = Math.pow(10, Math.floor(Math.log10(raw)));
  const m = raw / p;
  return (m < 1.5 ? 1 : m < 3 ? 2 : m < 7 ? 5 : 10) * p;
}
