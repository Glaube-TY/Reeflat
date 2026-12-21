export const minDay = 10101;
export const maxDay = 99991231;

export function calendarDate(day) {
 const date = new Date(2000, 0, 1);
 date.setFullYear(Math.floor(day / 10000), Math.floor(day / 100) % 100 - 1, day % 100);
 return date;
}

export function dayNumber(date) {
 return date.getFullYear() * 10000 + (date.getMonth() + 1) * 100 + date.getDate();
}

export function isDay(day) {
 if (!Number.isSafeInteger(day) || day < minDay || day > maxDay) return false;
 const date = new Date('2000-01-01T00:00:00Z');
 date.setUTCFullYear(Math.floor(day / 10000), Math.floor(day / 100) % 100 - 1, day % 100);
 return day === date.getUTCFullYear() * 10000 + (date.getUTCMonth() + 1) * 100 + date.getUTCDate();
}

export function dateInput(day) {
 const digits = String(day).padStart(8, '0');
 return digits.slice(0, 4) + '-' + digits.slice(4, 6) + '-' + digits.slice(6);
}

export function timeLabel(minutes) {
 return String(Math.floor(minutes / 60)).padStart(2, '0') + ':' + String(minutes % 60).padStart(2, '0');
}
