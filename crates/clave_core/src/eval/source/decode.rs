use crate::{
    Fault, Value,
    eval::{
        Function, Scope, fresh_id,
        scope::{Frame, Group, Locals},
    },
};
use std::{
    collections::{BTreeMap, VecDeque},
    rc::Rc,
};

fn fields(v: &Value) -> Result<Vec<&Value>, Fault> {
    match v {
        Value::List(xs) => Ok(xs.iter().collect()),
        _ => Err("expected saved value field list".into()),
    }
}

fn index(v: &Value) -> Result<usize, Fault> {
    let Value::Number(x) = v else {
        return Err("expected saved value index".into());
    };
    let x = x.0;
    if x < 0. || x >= usize::MAX as f64 || x.fract() != 0. {
        return Err("invalid saved value index".into());
    }
    Ok(x as usize)
}

enum Expr {
    Value(Value),
    Ref(usize),
}
impl Expr {
    fn parse(v: &Value, scope: &Scope, count: usize) -> Result<Self, Fault> {
        match v {
            Value::List(xs) if !xs.is_empty() => match xs.front() {
                Some(Value::Symbol(s)) if s == "ref" && xs.len() == 2 => {
                    let i = index(&xs[1])?;
                    if i >= count {
                        return Err("unknown saved value reference".into());
                    }
                    Ok(Self::Ref(i))
                }
                Some(Value::Symbol(s)) if s == "quote" && xs.len() == 2 => {
                    Ok(Self::Value(xs[1].clone()))
                }
                _ => Err("invalid saved value expression".into()),
            },
            Value::Symbol(_) => Ok(Self::Value(scope.raw_host(v)?)),
            Value::Function(_)
            | Value::Volatile(_)
            | Value::External(..)
            | Value::Native(..)
            | Value::Settling(..)
            | Value::PreviewNative(..) => Err("expected saved value expression".into()),
            _ => Ok(Self::Value(v.clone())),
        }
    }
    fn get(&self, values: &[Option<Value>]) -> Result<Value, Fault> {
        match self {
            Self::Value(v) => Ok(v.clone()),
            Self::Ref(i) => values[*i]
                .clone()
                .ok_or_else(|| "unavailable saved value reference".into()),
        }
    }
}

type Entries = Vec<(Expr, Expr)>;
enum Node {
    Fault(String),
    List(Vec<Expr>),
    Map(Entries),
    Gensym {
        rank: usize,
        prefix: String,
    },
    Closure {
        rank: usize,
        code: Expr,
        frames: Vec<Entries>,
        supplied: Vec<Expr>,
    },
}

impl Node {
    fn parse(def: &Value, scope: &Scope, count: usize) -> Result<Self, Fault> {
        let fields_vec = fields(def)?;
        let [Value::Symbol(tag), args @ ..] = fields_vec.as_slice() else {
            return Err("expected saved value tag".into());
        };
        let expr = |v: &Value| Expr::parse(v, scope, count);
        let exprs = |vs: &[&Value]| vs.iter().map(|v| expr(v)).collect::<Result<Vec<_>, _>>();
        let pairs = |vs: &[&Value]| {
            let (pairs, rest) = vs.as_chunks::<2>();
            if !rest.is_empty() {
                return Err("expected key/value pairs".to_owned());
            }
            pairs
                .iter()
                .map(|[k, v]| Ok((expr(k)?, expr(v)?)))
                .collect::<Result<Vec<_>, Fault>>()
        };
        match (tag.as_str(), args) {
            ("fault", [Value::String(reason)]) => Ok(Self::Fault(reason.clone())),
            ("list", items) => Ok(Self::List(exprs(items)?)),
            ("map", items) => Ok(Self::Map(pairs(items)?)),
            ("gensym", [rank, Value::String(prefix)]) => Ok(Self::Gensym {
                rank: index(rank)?,
                prefix: prefix.clone(),
            }),
            ("closure", [rank, code, frames, supplied]) => Ok(Self::Closure {
                rank: index(rank)?,
                code: expr(code)?,
                frames: fields(frames)?
                    .into_iter()
                    .map(|f| pairs(&fields(f)?))
                    .collect::<Result<Vec<_>, _>>()?,
                supplied: exprs(&fields(supplied)?)?,
            }),
            _ => Err("invalid saved value definition".into()),
        }
    }

    // Captured values may point back to their closure. Only the binding keys must be available during allocation.
    fn dependencies(&self, mut visit: impl FnMut(usize)) {
        let mut see = |expr: &Expr| {
            if let Expr::Ref(i) = expr {
                visit(*i)
            }
        };
        match self {
            Self::List(xs) => xs.iter().for_each(see),
            Self::Map(xs) => {
                for (k, v) in xs {
                    see(k);
                    see(v)
                }
            }
            Self::Closure {
                code,
                frames,
                supplied,
                ..
            } => {
                see(code);
                for frame in frames {
                    for (k, _) in frame {
                        see(k)
                    }
                }
                supplied.iter().for_each(see);
            }
            Self::Fault(_) | Self::Gensym { .. } => {}
        }
    }

    fn build(
        self,
        values: &[Option<Value>],
        group: &Rc<Group>,
        captures: &mut Vec<Expr>,
        ids: &Identities,
    ) -> Result<Value, Fault> {
        match self {
            Self::Fault(reason) => Ok(Value::Volatile(crate::eval::Invocation::failed(reason))),
            Self::List(xs) => Ok(Value::list(
                xs.iter()
                    .map(|x| x.get(values))
                    .collect::<Result<Vec<_>, _>>()?,
            )),
            Self::Map(xs) => {
                let mut map = im::OrdMap::new();
                for (k, v) in xs {
                    if map.insert(k.get(values)?, v.get(values)?).is_some() {
                        return Err("duplicate saved map key".into());
                    }
                }
                Ok(Value::Map(map))
            }
            Self::Gensym { rank, prefix } => {
                Ok(Value::sym(format!("\0{}{prefix}", ids.gensyms[&rank])))
            }
            Self::Closure {
                rank,
                code,
                frames,
                supplied,
            } => {
                let mut locals = Locals::default();
                for frame in frames {
                    let mut keys = Vec::new();
                    for (key, value) in frame {
                        keys.push((key.get(values)?, captures.len()));
                        captures.push(value);
                    }
                    locals.push_back(Frame::from_source(group, keys)?);
                }
                let supplied = supplied
                    .iter()
                    .map(|x| x.get(values))
                    .collect::<Result<_, _>>()?;
                Function::from_source(code.get(values)?, locals, supplied, ids.functions[&rank])
            }
        }
    }
}

#[derive(Default)]
struct Identities {
    functions: BTreeMap<usize, u64>,
    gensyms: BTreeMap<usize, String>,
}

impl Identities {
    fn register(&mut self, node: &Node) -> Result<(), Fault> {
        let duplicate = match node {
            Node::Closure { rank, .. } => self.functions.insert(*rank, 0).is_some(),
            Node::Gensym { rank, .. } => self.gensyms.insert(*rank, String::new()).is_some(),
            _ => false,
        };
        if duplicate {
            return Err("duplicate saved identity rank".into());
        }
        Ok(())
    }

    fn allocate(&mut self) {
        for id in self.functions.values_mut() {
            *id = fresh_id();
        }
        // Symbols compare by their spelling, so decimal IDs sort lexically including the delimiter.
        let mut names: Vec<_> = (0..self.gensyms.len())
            .map(|_| format!("{}:", fresh_id()))
            .collect();
        names.sort_unstable();
        for (name, new) in self.gensyms.values_mut().zip(names) {
            *name = new;
        }
    }
}

// r[impl writer.closures] r[impl writer.identity]
pub(in crate::eval) fn restore(scope: &Scope, forms: &[Value]) -> Result<Value, Fault> {
    let [defs, root] = forms else {
        return Err("restore-value expects definitions and a root".into());
    };
    let defs = fields(defs)?;
    let count = defs.len();
    let root = Expr::parse(root, scope, count)?;
    let mut nodes = Vec::with_capacity(count);
    let mut incoming = vec![0; count];
    let mut dependents = vec![Vec::new(); count];
    let mut ready = VecDeque::new();
    let mut ids = Identities::default();
    for (i, def) in defs.into_iter().enumerate() {
        let node = Node::parse(def, scope, count)?;
        ids.register(&node)?;
        node.dependencies(|dep| {
            incoming[i] += 1;
            dependents[dep].push(i)
        });
        if incoming[i] == 0 {
            ready.push_back(i)
        }
        nodes.push(Some(node));
    }
    ids.allocate();
    let group = Group::source_table();
    let mut captures = Vec::new();
    let mut values = vec![None; count];
    let mut built = 0;
    while let Some(i) = ready.pop_front() {
        let node = nodes[i].take().expect("each node becomes ready once");
        values[i] = Some(node.build(&values, &group, &mut captures, &ids)?);
        built += 1;
        for &j in &dependents[i] {
            incoming[j] -= 1;
            if incoming[j] == 0 {
                ready.push_back(j);
            }
        }
    }
    if built != count {
        return Err("eager cycle in saved value".into());
    }
    let captures = captures
        .iter()
        .map(|x| x.get(&values))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(group.finish_source(captures, root.get(&values)?))
}
