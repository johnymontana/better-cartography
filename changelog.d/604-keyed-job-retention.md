Keep keyed job outcomes in a separate bounded terminal window so ordinary
imports and canvas rendering cannot cause a same-key retry to repeat work.
Journal listings keep keyed and unkeyed outcomes independently while exact
historical lookups retain their existing behavior.
