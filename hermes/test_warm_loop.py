"""The warm worker survives a transport that fails while being closed idle."""

import asyncio
import unittest

from workflow_runner.warm import WarmLoop


class WarmLoopIdleCloseTests(unittest.TestCase):
    def test_failed_idle_close_keeps_the_worker_running(self):
        async def scenario():
            loop = WarmLoop(journal=None, connect=None, completed=None, idle_seconds=0.01)
            closed = []

            async def broken_close(*_):
                closed.append(True)
                raise ConnectionResetError("peer went away during the idle window")

            loop._stack.push_async_exit(broken_close)
            loop._client = object()
            queue = asyncio.Queue()
            worker = asyncio.ensure_future(loop.run(queue))
            for _ in range(200):
                if closed:
                    break
                await asyncio.sleep(0.005)
            self.assertTrue(closed, "idle timeout never released the connection")
            self.assertFalse(worker.done(), "a failed idle close stopped the worker")
            self.assertIsNone(loop._client)
            await queue.put(None)
            await asyncio.wait_for(worker, 1)

        asyncio.run(scenario())


if __name__ == "__main__":
    unittest.main()
