// Odd white space: NBSP indentation, a zero width no-break space, NEL, form feed, vertical tab.
export function nbsp(): number {
  return 1;
}
﻿export function afterFeff(): number { return nbsp(); }
export function afterNel(): number { return afterFeff(); }
export function afterFormFeed(): number { return afterNel(); }
export function afterVerticalTab(): number { return afterFormFeed(); }
   	  
export const trailing = afterVerticalTab();   	
