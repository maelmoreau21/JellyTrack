import type { App } from '../../runtime/app';
import { mediaTypeLabel, type Recap } from './recap';

interface LabelStyle {
  size: number;
  color: string;
  align?: CanvasTextAlign;
  bold?: boolean;
  maxWidth?: number;
}

/** Draws the recap as a 1080 × 1350 PNG and returns it as a data address. */
export function drawInfographic(app: App, recap: Recap): string {
  const { formatHours } = app.Utils;
  const t = (key: string) => String(app.I18n.t(key));
  const canvas = document.createElement('canvas');
  canvas.width = 1080;
  canvas.height = 1350;
  const context = canvas.getContext('2d');
  if (!context) throw new Error(t('ui.cannotGenerateTheInfographic'));

  const label = (text: unknown, x: number, y: number, { size, color, align = 'left', bold = false, maxWidth }: LabelStyle) => {
    context.fillStyle = color;
    context.font = `${bold ? 'bold ' : ''}${size}px system-ui, sans-serif`;
    context.textAlign = align;
    context.fillText(String(text), x, y, maxWidth);
  };
  const card = (x: number, y: number, width: number, height: number, color = 'rgba(30,41,59,.75)') => {
    context.fillStyle = color;
    context.strokeStyle = 'rgba(148,163,184,.2)';
    context.lineWidth = 2;
    context.beginPath();
    context.roundRect(x, y, width, height, 20);
    context.fill();
    context.stroke();
  };

  const background = context.createLinearGradient(0, 0, 1080, 1350);
  background.addColorStop(0, '#0f172a');
  background.addColorStop(.4, '#1e1b4b');
  background.addColorStop(1, '#090d16');
  context.fillStyle = background;
  context.fillRect(0, 0, 1080, 1350);
  const glow = context.createRadialGradient(540, 200, 10, 540, 200, 450);
  glow.addColorStop(0, 'rgba(170,92,195,.4)');
  glow.addColorStop(1, 'transparent');
  context.fillStyle = glow;
  context.fillRect(0, 0, 1080, 600);

  label('JellyTrack Rewind', 540, 150, { size: 56, color: '#fff', align: 'center', bold: true });
  label(t('newsletter.monthlyRecap'), 540, 200, { size: 28, color: '#cbd5e1', align: 'center', maxWidth: 960 });
  label(recap.dateRange, 540, 240, { size: 20, color: '#94a3b8', align: 'center' });

  const caption: LabelStyle = { size: 22, color: '#94a3b8', align: 'center' };
  card(80, 310, 440, 160);
  card(560, 310, 440, 160);
  label(formatHours(recap.totalHours), 300, 390, { size: 52, color: '#34d399', align: 'center', bold: true });
  label(t('newsletter.hoursWatched'), 300, 435, caption);
  label(recap.totalPlays, 780, 390, { size: 52, color: '#60a5fa', align: 'center', bold: true });
  label(t('newsletter.totalPlays'), 780, 435, caption);

  label(t('newsletter.videoPodium'), 80, 540, { size: 36, color: '#fff', bold: true });
  const medals = ['#facc15', '#cbd5e1', '#d97706'];
  recap.media.slice(0, 3).forEach((item, index) => {
    const y = 580 + index * 120;
    card(80, y, 920, 100);
    label(index + 1, 130, y + 65, { size: 42, color: medals[index]!, align: 'center', bold: true });
    label(item.title, 190, y + 47, { size: 26, color: '#f8fafc', bold: true, maxWidth: 650 });
    label(mediaTypeLabel(app, item.type), 190, y + 80, { size: 20, color: '#94a3b8' });
    label(formatHours(item.hours), 960, y + 60, { size: 28, color: '#34d399', align: 'right', bold: true });
  });

  if (recap.leader) {
    card(80, 980, 920, 140, 'rgba(79,70,229,.3)');
    label(t('newsletter.bestViewer'), 120, 1030, { size: 22, color: '#a5b4fc' });
    label(recap.leader.username, 120, 1075, { size: 36, color: '#fff', bold: true, maxWidth: 650 });
    label(formatHours(Math.round(recap.leader.hours || 0)), 960, 1055, { size: 44, color: '#c084fc', align: 'right', bold: true });
  }
  label(t('ui.generatedWithJellytrackForJellyfin'), 540, 1260, { size: 18, color: '#64748b', align: 'center' });
  return canvas.toDataURL('image/png');
}
