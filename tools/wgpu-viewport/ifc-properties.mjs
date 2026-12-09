export const MAX_IFC_BYTES = 128 * 1024 * 1024;

export function openModel(api, bytes) {
  if (bytes.length > MAX_IFC_BYTES) throw new Error('IFC exceeds the 128 MiB input limit.');
  const model = api.OpenModel(bytes, { MEMORY_LIMIT: 256 * 1024 * 1024 });
  if (model < 0 || !api.IsModelOpen(model)) throw new Error('Could not open the original IFC.');
  const all = api.GetAllLines(model);
  const lines = new Set();
  try {
    for (let i = 0, count = all.size(); i < count; i++) lines.add(all.get(i));
  } finally {
    all.delete();
  }
  return { model, lines };
}

function text(value) {
  value = value?.value ?? value;
  return ['string', 'number', 'boolean'].includes(typeof value) ? String(value) : '';
}

function propertyValue(property) {
  const list = property?.EnumerationValues ?? property?.ListValues;
  if (Array.isArray(list)) return list.map(text).filter(value => value !== '').join(', ');
  return text(property?.NominalValue);
}

export async function describePart(api, {model, lines}, expressId, globalId) {
  if (!Number.isSafeInteger(expressId) || expressId <= 0 || !globalId) {
    throw new Error('An IFC Express ID and GlobalId are required.');
  }
  const element = lines.has(expressId) ? api.GetLine(model, expressId) : null;
  if (!element || text(element.GlobalId) !== globalId) {
    throw new Error('The selected part does not match this IFC file.');
  }

  const instance = await api.properties.getPropertySets(model, expressId, false, false);
  const types = await api.properties.getTypeProperties(model, expressId, false);
  const sets = instance.map(set => ({set, source:'instance'}));
  for (const type of types) {
    for (const ref of type?.HasPropertySets ?? []) {
      const set = lines.has(ref.value) ? api.GetLine(model, ref.value) : null;
      if (set) sets.push({set, source:'type'});
    }
  }
  const found = new Map();
  for (const {set, source} of sets) {
    if (!Array.isArray(set?.HasProperties) || found.has(set.expressID)) continue;
    const name = text(set.Name);
    const properties = [];
    for (const ref of set.HasProperties) {
      const property = lines.has(ref.value) ? api.GetLine(model, ref.value) : null;
      const label = text(property?.Name);
      const value = propertyValue(property);
      if (label && value !== '') properties.push([label, value]);
    }
    if (name && properties.length) found.set(set.expressID, { name, source, properties });
  }
  return [...found.values()];
}

export function formatSets(sets) {
  return sets.length
    ? sets.map(set => [set.source === 'type' ? set.name + ' (type)' : set.name, ...set.properties.map(([label, value]) => `  ${label}: ${value}`)].join('\n')).join('\n\n')
    : 'No readable property sets.';
}
