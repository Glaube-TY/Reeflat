import {createIcon} from '../../../sdk/plugin/icons.js';

export function node(tag, className, text) {
  const element = document.createElement(tag);
  if (className) element.className = className;
  if (text !== undefined) element.textContent = text;
  return element;
}

export function button(title, action, icon, className) {
  const control = node('button', className);
  control.type = 'button';
  control.dataset.rfVariant = 'ghost';
  control.addEventListener('click', action);
  if (icon) {
    control.dataset.rfSize = 'icon';
    control.setAttribute('aria-label', title);
    control.title = title;
    control.append(createIcon(icon, {size:16}));
  } else {
    control.textContent = title;
  }
  return control;
}

export function eventCard(event, text, api, compact = false) {
  const card = node('div', 'calendar-item calendar-event');
  card.dataset.eventId = event.eventId;
  const title = button(event.title, () => api.openEvent(event), null, 'calendar-item-title');
  title.dataset.focusKey = event.eventId;
  title.disabled = api.readOnly;
  const start = api.clock(event.startAt), time = start + '–' + api.clock(event.endAt);
  title.title = time + ' · ' + event.title;
  title.setAttribute('aria-label', title.title);
  title.replaceChildren(node('small', 'calendar-item-time', compact ? start : time), node('span', 'calendar-item-name', event.title));
  card.append(title);
  if (!api.readOnly) {
    card.append(button(text("calendar.actionsFor") + event.title, click => api.eventMenu(event, click),
      'reeflat-more', 'calendar-item-action'));
    card.addEventListener('contextmenu', click => api.eventMenu(event, click));
  }
  return card;
}
