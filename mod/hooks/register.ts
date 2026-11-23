// Dakor companion mod. Every 5 s it sends this session's usage to Dakor, shows
// under the prompt what waits for you, submits an instruction typed for this session in Dakor, and
// stops the session when asked to. With Dakor stopped it says nothing and does nothing.
import type { Register } from 'claude-code'

// What this mod can do, sent as `mod` at each sync: 2 stops its session when Dakor asks, 3 also
// says when a message it took did not go in. The same scale is MOD_UNNUMBERED in src/routes.rs (what
// a mod that sends no number is taken for) and modReady in public/index.html (what the page asks for).
const PROTOCOL = 3

export const register: Register = (on) => {
  // The main loop's running turn, the one a stop from Dakor ends.
  let turn: string | undefined
  // The 5 s sync, one per process: a second session.start cancels the first before starting its own.
  let tick: { cancel: () => void } | undefined
  // Messages taken from Dakor that did not go in, said one per sync until Dakor has them.
  const failed: string[] = []
  on('turn.start', async ($, e, next) => {
    if (e.agentId === undefined) turn = e.turnId
    return next(e)
  })
  on('turn.complete', async ($, e, next) => {
    if (e.agentId === undefined && e.turnId === turn) turn = undefined
    return next(e)
  })
  on('session.start', async ($, e, next) => {
    // Where Dakor keeps its files: DAKOR_HOME when the session has it, as a test server sets it.
    const user = (await $.env.get('USERPROFILE')) ?? (await $.env.get('HOME'))
    const home = (await $.env.get('DAKOR_HOME')) ?? `${user}/.dakor`
    const debug = (what: string, error: unknown) => $.ui.log(`dakor mod: ${what}: ${error}`, { to: 'debug' })

    // Typed by the user in Dakor: their own words, so it goes in as theirs. A slash command
    // (/rename, /model, /compact) runs as one, the way the person would type it: only a name the
    // session lists as a command, alone or followed by a space, so that a path (/var/tmp/x) or any
    // other text starting with a slash stays a message. Both calls resolve once the session is idle,
    // which is why the sync does not wait for this.
    const deliver = async (text: string) => {
      try {
        const typed = /^\/([\w:-]+)(?:\s+([\s\S]*))?$/.exec(text)
        const name = typed?.[1]
        if (name !== undefined && (await $.command.list()).some((c) => c.name === name)) {
          await $.command.run({ command: name, args: (typed?.[2] ?? '').trim() })
        } else {
          const entered = await $.prompt.submit({ text, asUser: true })
          if (entered.drop !== undefined) throw new Error(entered.drop)
        }
      } catch (error) {
        // Kept, and said to Dakor at the next sync: the page shows it as not delivered.
        failed.push(text)
        debug('a message did not go in', error)
      }
    }

    const sync = async () => {
      // Read every time: after /resume or /clear the process goes on under another id, and no
      // session.start fires for it.
      const session = await $.session.id()
      // Written by Dakor at start: { url, token }. Missing: Dakor is not running.
      let endpoint: { url: string; token: string }
      try {
        endpoint = JSON.parse(await $.fs.read(`${home}/endpoint.json`))
      } catch {
        return $.ui.status(undefined)
      }
      const report = failed[0]
      let res
      try {
        res = await $.http.fetch(`${endpoint.url}/mod/sync`, {
          method: 'POST',
          headers: { 'content-type': 'application/json', authorization: `Bearer ${endpoint.token}` },
          body: JSON.stringify({ session, usage: await $.session.usage(), mod: PROTOCOL, failed: report }),
        })
      } catch {
        // A refused connection: Dakor stopped and left its endpoint file.
        return $.ui.status(undefined)
      }
      if (!res.ok) return $.ui.status(undefined)
      if (report !== undefined) failed.shift()
      const { waiting, here, instruction, stop, line } = JSON.parse(res.text)
      // Stopped from Dakor: the running turn ends with its tools; "exit" then quits the session,
      // whose transcript stays for `claude --resume`.
      if (stop) {
        if (turn) await $.turn.abort({ turnId: turn }).catch(() => undefined)
        if (stop === 'exit') void $.command.run({ command: 'exit' }).catch((error) => debug('exit did not run', error))
      }
      if (instruction) void deliver(instruction)
      // The server writes the line in the page's language; an older server does not.
      $.ui.status(line ?? (waiting ? `dakor · ${waiting} waiting for you${here ? `, ${here} here` : ''}` : 'Dakor · nothing waiting'))
    }

    tick?.cancel()
    tick = $.clock.every(5000, () => {
      // A missing endpoint file or a refused connection is Dakor stopped, and is silent. Anything
      // else is a fault of this mod or of the answer: no line under the prompt, and the debug log says why.
      void sync().catch((error) => {
        $.ui.status(undefined)
        debug('sync failed', error)
      })
    })
    return next(e)
  })
}
