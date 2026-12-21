use super::Item;

impl Item {
    pub fn external(id: String, name: String, description: String) -> Self {
        Self { id, title: name.clone(), name, description, keys: Vec::new(), builtin: None, args: true,
            row_key: String::new(), label: String::new(), keycaps: Vec::new() }
    }
}

impl PartialEq for Item {
    fn eq(&self, other: &Self) -> bool {
        (&self.id, &self.name, &self.title, &self.description, &self.keys, self.builtin, self.args)
            == (&other.id, &other.name, &other.title, &other.description, &other.keys, other.builtin, other.args)
    }
}
