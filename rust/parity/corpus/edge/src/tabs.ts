// Tabs for indentation, and tabs inside lines.
export class Tabbed {
	value	=	1;

	method(): number {
		if (this.value > 0) {
			return	this.value;
		}
		return 0;
	}
}

export function	tabbedCall(): number {
	return new Tabbed().method();
}
