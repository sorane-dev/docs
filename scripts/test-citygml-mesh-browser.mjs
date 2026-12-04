// SPDX-License-Identifier: AGPL-3.0-only
import assert from 'node:assert/strict';
import { chromium } from 'playwright-core';

const url = process.env.IBIS_MESH_TEST_URL ?? 'http://127.0.0.1:8794/mesh-preview/';
const chrome = process.env.IBIS_CHROME_PATH ?? (process.platform === 'darwin'
  ? '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'
  : '/usr/bin/google-chrome');

const ring = (coords) => '<g:LinearRing><g:posList>' + coords.trim() + '</g:posList></g:LinearRing>';
const face = (name, exterior, interior = '') => '<g:Polygon g:id="' + name + '"><g:exterior>' + ring(exterior)
  + '</g:exterior>' + (interior ? '<g:interior>' + ring(interior) + '</g:interior>' : '') + '</g:Polygon>';

const roof = face('roof',
  '35 139 12 35 139.004 12 35.004 139.004 12 35.004 139 12 35 139 12',
  '35.001 139.001 12 35.003 139.001 12 35.003 139.003 12 35.001 139.003 12 35.001 139.001 12');
const wall = face('wall', '35 139 0 35 139.004 0 35 139.004 12 35 139 12 35 139 0');
const lower = face('lod1', '35 139 0 35 139.004 0 35.004 139.004 0 35.004 139 0 35 139 0');
const solid = (level, body) => '<b:lod' + level + 'Solid><g:Solid><g:exterior><g:CompositeSurface>'
  + body + '</g:CompositeSurface></g:exterior></g:Solid></b:lod' + level + 'Solid>';
const member = (body) => '<g:surfaceMember>' + body + '</g:surfaceMember>';
const fixture = [
  '<c:CityModel xmlns:c="http://www.opengis.net/citygml/2.0" xmlns:b="http://www.opengis.net/citygml/building/2.0"',
  'xmlns:g="http://www.opengis.net/gml" xmlns:x="http://www.w3.org/1999/xlink">',
  '<g:boundedBy><g:Envelope srsName="http://www.opengis.net/def/crs/EPSG/0/6697" srsDimension="3"/></g:boundedBy>',
  '<c:cityObjectMember><b:Building g:id="first"><b:measuredHeight uom="m">12</b:measuredHeight>',
  solid(1, member(lower)),
  solid(2, '<g:surfaceMember x:href="#roof"/>' + member(wall)),
  '<b:boundedBy><b:RoofSurface><b:lod2MultiSurface><g:MultiSurface>' + member(roof),
  '</g:MultiSurface></b:lod2MultiSurface></b:RoofSurface></b:boundedBy>',
  '</b:Building></c:cityObjectMember>',
  '<c:cityObjectMember><b:Building g:id="second-building">',
  solid(2, '<g:surfaceMember x:href="https://example.invalid/test.gml#face"/>'),
  solid(1, member(lower.replace('g:id="lod1"', 'g:id="second"'))),
  '</b:Building></c:cityObjectMember></c:CityModel>',
].join('\n');

const browser = await chromium.launch({
  executablePath: chrome, headless: true,
  args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader'],
});
try {
  const page = await browser.newPage();
  await page.goto(url);
  const summary = await page.evaluate(async (xml) => {
    const { cityGmlAttributesAt, readCityGml } = await import('./citygml.js');
    const { positions, ...summary } = readCityGml(xml, 20);
    const limited = readCityGml(xml, 10);
    const roofTriangles = positions.slice(0, 8 * 9);
    let roofArea = 0;
    for (let i = 0; i < roofTriangles.length; i += 9) {
      const [ax, , az, bx, , bz, cx, , cz] = roofTriangles.slice(i, i + 9);
      roofArea += Math.abs((bx - ax) * (cz - az) - (bz - az) * (cx - ax)) / 2;
    }
    const width = Math.max(...positions.filter((_, i) => i % 3 === 0));
    const depth = -Math.min(...positions.filter((_, i) => i % 3 === 2));
    return { ...summary, triangles: positions.length / 9, ratio: roofArea / (width * depth),
      height: Math.min(...positions.filter((_, i) => i % 3 === 1)),
      limit: [limited.limited, limited.positions.length / 9],
      first: cityGmlAttributesAt(summary.attributeRanges, 0),
      last: cityGmlAttributesAt(summary.attributeRanges, 11),
      beyond: cityGmlAttributesAt(summary.attributeRanges, 12) };
  }, fixture);
  assert.deepEqual(summary.counts, { 1: 1, 2: 1 });
  assert.equal(summary.skipped, 1);
  assert.equal(summary.polygons, 3);
  assert.equal(summary.triangles, 12);
  assert.ok(Math.abs(summary.ratio - 0.75) < 0.001, 'the roof hole must remain open');
  assert.equal(summary.height, -12, 'relative elevation must remain in metres');
  assert.deepEqual(summary.limit, [true, 10]);
  assert.deepEqual(summary.first, [['種別', 'Building'], ['gml:id', 'first'], ['計測高さ', '12 m']]);
  assert.deepEqual(summary.last, [['種別', 'Building'], ['gml:id', 'second-building']]);
  assert.equal(summary.beyond, null);
  await page.locator('#file:enabled').waitFor({ state: 'attached' });
  await page.locator('#file').setInputFiles({
    name: 'buildings.gml', mimeType: 'application/xml', buffer: Buffer.from(fixture),
  });
  await page.waitForFunction(() => /12 三角形 · LOD2 1／LOD1 1|開けませんでした/.test(document.querySelector('#status').textContent));
  assert.match(await page.locator('#status').innerText(), /12 三角形 · LOD2 1／LOD1 1/);
  assert.ok(await page.locator('#reset').isEnabled());
  const box = await page.locator('#viewport canvas').boundingBox();
  assert.ok(box);
  for (const [x, y] of [[0.5, 0.5], [0.47, 0.5], [0.53, 0.5], [0.5, 0.46], [0.5, 0.54], [0.44, 0.5], [0.56, 0.5]]) {
    await page.mouse.click(box.x + box.width * x, box.y + box.height * y);
    if (await page.locator('#inspector').isVisible()) break;
  }
  assert.match(await page.locator('#inspector #attributes').innerText(), /gml:id\s+(first|second-building)/);
  console.log('PASS: CityGML LOD, XLink, geometry and building attribute selection');
} finally {
  await browser.close();
}
